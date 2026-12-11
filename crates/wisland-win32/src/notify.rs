use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, Row, params};

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationItem {
    pub id: u64,
    pub kind: String,
    pub name: String,
    pub sender: String,
    pub body: String,
    pub app_id: String,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastApp {
    pub kind: String,
    pub name: String,
}

/// Reads new toasts after establishing a baseline on the first successful poll.
pub struct WpnDbPoller {
    path: PathBuf,
    apps: BTreeMap<String, ToastApp>,
    last_order: Option<i64>,
    last_id: Option<u64>,
}

impl WpnDbPoller {
    pub fn new(toast_apps: BTreeMap<String, ToastApp>) -> Self {
        let path = std::env::var_os("LOCALAPPDATA").map_or_else(PathBuf::new, |root| {
            PathBuf::from(root).join("Microsoft/Windows/Notifications/wpndatabase.db")
        });
        Self::with_path(path, toast_apps)
    }

    pub fn with_path(path: impl Into<PathBuf>, toast_apps: BTreeMap<String, ToastApp>) -> Self {
        Self {
            path: path.into(),
            apps: toast_apps
                .into_iter()
                .filter(|(prefix, _)| !prefix.is_empty())
                .map(|(prefix, app)| (prefix.to_lowercase(), app))
                .collect(),
            last_order: None,
            last_id: None,
        }
    }

    pub fn poll(&mut self) -> Vec<NotificationItem> {
        self.read().unwrap_or_default()
    }

    fn read(&mut self) -> Option<Vec<NotificationItem>> {
        let snapshot = Snapshot::new().ok()?;
        let path = snapshot.0.join("snapshot.db");
        copy_snapshot(&self.path, &path).ok()?;
        let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        let Some(last_id) = self.last_id else {
            let (order, id) = conn
                .query_row(
                    "SELECT MAX(ArrivalTime), COALESCE(MAX(Id), 0) FROM Notification",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .ok()?;
            self.last_order = order;
            self.last_id = Some(id);
            return Some(Vec::new());
        };
        let mut statement = conn
            .prepare(
                "SELECT n.Id, h.PrimaryId, n.ArrivalTime, n.Type, n.Payload
             FROM Notification n LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId
             WHERE n.Id > ?1 ORDER BY n.Id",
            )
            .ok()?;
        let mut rows = statement.query(params![last_id]).ok()?;
        let mut notifications = Vec::new();
        let mut latest_id = last_id;
        let mut latest_order = self.last_order;
        while let Some(row) = rows.next().ok()? {
            latest_id = row.get(0).ok()?;
            let arrival: Option<i64> = row.get(2).unwrap_or(None);
            latest_order = latest_order.max(arrival);
            if let Some(item) = self.notification(row, latest_id, arrival) {
                notifications.push(item);
            }
        }
        self.last_order = latest_order;
        self.last_id = Some(latest_id);
        Some(notifications)
    }

    fn notification(
        &self,
        row: &Row<'_>,
        id: u64,
        arrival: Option<i64>,
    ) -> Option<NotificationItem> {
        let kind = row.get::<_, Option<String>>(3).ok()?.unwrap_or_default();
        if !(kind.is_empty() || kind.eq_ignore_ascii_case("toast")) {
            return None;
        }
        let app_id: String = row.get(1).ok()?;
        let lower = app_id.to_lowercase();
        let (_, app) = self
            .apps
            .iter()
            .filter(|(prefix, _)| {
                lower.strip_prefix(prefix.as_str()).is_some_and(|rest| {
                    rest.chars()
                        .next()
                        .is_none_or(|next| !next.is_alphanumeric())
                })
            })
            .max_by_key(|(prefix, _)| prefix.len())?;
        let payload = match row.get_ref(4).ok()? {
            rusqlite::types::ValueRef::Text(bytes) | rusqlite::types::ValueRef::Blob(bytes) => {
                bytes
            }
            _ => &[],
        };
        let (sender, body) = parse_toast_xml(&String::from_utf8_lossy(payload));
        Some(NotificationItem {
            id,
            kind: app.kind.clone(),
            name: if app.name.is_empty() {
                app.kind.clone()
            } else {
                app.name.clone()
            },
            sender,
            body,
            app_id,
            timestamp: arrival.filter(|ticks| *ticks > 0).map_or_else(
                || {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs_f64()
                },
                |ticks| (ticks - 116_444_736_000_000_000) as f64 / 1e7,
            ),
        })
    }
}

struct Snapshot(PathBuf);

impl Snapshot {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        loop {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("wisland-wpn-{}-{sequence}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        for file in [
            "snapshot.db-shm",
            "snapshot.db-wal",
            "snapshot.db-journal",
            "snapshot.db",
        ] {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

/// Copies the main file and WAL with shared file handles, without opening the live DB in SQLite.
fn copy_snapshot(source: &Path, target: &Path) -> io::Result<()> {
    fn stamp(path: &Path) -> io::Result<Option<(u64, SystemTime)>> {
        match fs::metadata(path) {
            Ok(info) => Ok(Some((info.len(), info.modified()?))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    let wal = sidecar(source, "-wal");
    let journal = sidecar(source, "-journal");
    let before = (stamp(source)?, stamp(&wal)?);
    if stamp(&journal)?.is_some() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    io::copy(&mut File::open(source)?, &mut File::create_new(target)?)?;
    if before.1.is_some() {
        io::copy(
            &mut File::open(&wal)?,
            &mut File::create_new(sidecar(target, "-wal"))?,
        )?;
    }
    if before != (stamp(source)?, stamp(&wal)?) || stamp(&journal)?.is_some() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    Ok(())
}

/// Extracts up to four nonempty text nodes in document order, capped at 200 characters each.
pub fn extract_toast_texts(xml: &str) -> Vec<String> {
    let mut remaining = xml;
    let mut current = None::<String>;
    let mut texts = Vec::new();
    while let Some(start) = remaining.find('<') {
        if let Some(text) = &mut current {
            text.push_str(&remaining[..start]);
        }
        remaining = &remaining[start..];
        if remaining.starts_with("<!DOCTYPE") || remaining.starts_with("<!ENTITY") {
            return Vec::new();
        }
        if let Some(comment) = remaining.strip_prefix("<!--") {
            let Some((_, rest)) = comment.split_once("-->") else {
                break;
            };
            remaining = rest;
            continue;
        }
        let Some(end) = tag_end(remaining) else { break };
        let tag = &remaining[1..end];
        remaining = &remaining[end + 1..];
        if tag.trim_end().eq_ignore_ascii_case("/text") {
            if let Some(text) = current.take() {
                let decoded = text
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&");
                if !decoded.trim().is_empty() {
                    texts.push(decoded.trim().chars().take(200).collect());
                    if texts.len() == 4 {
                        break;
                    }
                }
            }
        } else if tag
            .split_ascii_whitespace()
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("text"))
            && !tag.trim_end().ends_with('/')
        {
            current = Some(String::new());
        }
    }
    texts
}

fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (index, byte) in tag.bytes().enumerate().skip(1) {
        match (quote, byte) {
            (None, b'>') => return Some(index),
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(open), close) if open == close => quote = None,
            _ => {}
        }
    }
    None
}

/// Returns an empty sender for single-line toasts, where the only text is the preview body.
pub fn parse_toast_xml(xml: &str) -> (String, String) {
    match extract_toast_texts(xml).as_slice() {
        [sender, body, ..] => (
            sender.chars().take(40).collect(),
            body.chars().take(120).collect(),
        ),
        [body] => (String::new(), body.chars().take(120).collect()),
        [] => (String::new(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_chinese_xml_entities_once_and_preserves_multiline_text() {
        let xml = "<toast><visual><binding><text id=\"1\">\u{5c0f}\u{660e}</text>\n<TEXT>\n\u{4f60}\u{597d} &amp; &lt; &gt; &quot; &apos; &amp;lt;\nsecond line\n</TEXT></binding></visual></toast>";
        assert_eq!(
            parse_toast_xml(xml),
            (
                "\u{5c0f}\u{660e}".into(),
                "\u{4f60}\u{597d} & < > \" ' &lt;\nsecond line".into()
            )
        );
    }

    #[test]
    fn handles_single_line_empty_and_malformed_payloads() {
        assert_eq!(
            parse_toast_xml("<toast><text/> <text> only </text></toast>"),
            (String::new(), "only".into())
        );
        for bad in [
            "",
            "<toast><text>truncated",
            "<toast><text>unclosed</toast>",
        ] {
            assert_eq!(parse_toast_xml(bad), (String::new(), String::new()));
        }
        assert_eq!(
            parse_toast_xml("<toast><text>&bogus;</text><text>truncated"),
            (String::new(), "&bogus;".into())
        );
        assert!(
            extract_toast_texts(
                "<!DOCTYPE toast [<!ENTITY test 'no'>]><toast><text>&test;</text></toast>"
            )
            .is_empty()
        );
    }

    #[test]
    fn reads_only_new_mapped_toasts_from_a_wal_database() -> rusqlite::Result<()> {
        let fixture = Snapshot::new().unwrap();
        let path = fixture.0.join("snapshot.db");
        let writer = Connection::open(&path)?;
        writer.execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE NotificationHandler (RecordId INTEGER PRIMARY KEY, PrimaryId TEXT NOT NULL);
            CREATE TABLE Notification (Id INTEGER PRIMARY KEY, HandlerId INTEGER NOT NULL,
                ArrivalTime INTEGER, Type TEXT, Payload BLOB);
            INSERT INTO NotificationHandler VALUES (10, 'Chat.App-123'), (11, 'Chat.AppExtension');
            INSERT INTO Notification VALUES (1, 10, 116444736010000000, 'toast', '<text>old</text>');")?;
        let mut poller = WpnDbPoller::with_path(
            path,
            BTreeMap::from([(
                "chat.app".into(),
                ToastApp {
                    kind: "chat".into(),
                    name: "Chat".into(),
                },
            )]),
        );
        assert!(poller.poll().is_empty());
        assert_eq!(poller.last_id, Some(1));
        writer.execute_batch("INSERT INTO Notification VALUES
            (2, 10, 116444736020000000, 'Toast', '<toast><text>Alice</text><text>Hello &amp; welcome</text></toast>'),
            (3, 11, 116444736030000000, 'toast', '<text>unknown app</text>'),
            (4, 10, 116444736040000000, 'tile', '<text>not a toast</text>');")?;
        assert_eq!(
            poller.poll(),
            vec![NotificationItem {
                id: 2,
                kind: "chat".into(),
                name: "Chat".into(),
                sender: "Alice".into(),
                body: "Hello & welcome".into(),
                app_id: "Chat.App-123".into(),
                timestamp: 2.0,
            }]
        );
        assert_eq!(poller.last_id, Some(4));
        assert_eq!(poller.last_order, Some(116444736040000000));
        assert!(poller.poll().is_empty());
        Ok(())
    }
}
