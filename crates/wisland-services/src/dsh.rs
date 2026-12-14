use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq)]
pub struct DshNotification {
    pub session_id: String,
    pub title: String,
    pub body: String,
    pub timestamp: f64,
}

#[derive(Debug, Error)]
pub enum DshError {
    #[error("cannot read session log: {0}")]
    Io(#[from] io::Error),
    #[error("invalid session JSON at line {line}: {source}")]
    Json {
        line: usize,
        source: serde_json::Error,
    },
}

pub fn decode_zstd_jsonl(bytes: &[u8]) -> Result<Vec<Value>, DshError> {
    decode_jsonl(BufReader::new(zstd::stream::read::Decoder::new(bytes)?))
}

fn decode_jsonl(reader: impl BufRead) -> Result<Vec<Value>, DshError> {
    let mut records = Vec::new();
    visit_jsonl(reader, |_, record| records.push(record))?;
    Ok(records)
}

fn visit_jsonl(
    mut reader: impl BufRead,
    mut visit: impl FnMut(usize, Value),
) -> Result<(), DshError> {
    let mut buffer = String::new();
    let mut index = 0;
    for line in 1.. {
        buffer.clear();
        if reader.read_line(&mut buffer)? == 0 {
            break;
        }
        let text = buffer.trim_start_matches('\u{feff}').trim();
        if !text.is_empty() {
            let record =
                serde_json::from_str(text).map_err(|source| DshError::Json { line, source })?;
            visit(index, record);
            index += 1;
        }
    }
    Ok(())
}

pub fn extract_latest_assistant_reply(records: &[Value], max_chars: usize) -> Option<String> {
    records
        .iter()
        .rev()
        .find_map(assistant_text)
        .map(|text| truncate(&text, max_chars))
}

fn assistant_text(record: &Value) -> Option<String> {
    let content = if record["type"] == "assistant/message" {
        record
            .pointer("/data/message/content")
            .or_else(|| record.pointer("/data/content"))?
    } else if record["role"] == "assistant" {
        record.get("content").or_else(|| record.get("text"))?
    } else {
        return None;
    };
    content_text(content)
}

fn content_text(content: &Value) -> Option<String> {
    let text = if let Some(text) = content.as_str() {
        text.trim().to_owned()
    } else {
        content
            .as_array()?
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| non_empty(&block["text"]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    (!text.is_empty()).then_some(text)
}

fn non_empty(value: &Value) -> Option<&str> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

fn truncate(text: &str, max_chars: usize) -> String {
    let end = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(index, _)| index);
    text[..end].trim_end().to_owned()
}

struct FileState {
    modified: SystemTime,
    size: u64,
    last_reply: Option<(usize, u64)>,
    primed: bool,
}

/// Polls a sessions directory recursively. The first scan of each file emits only
/// its latest reply; later scans emit new replies in chronological order.
pub struct DshWatcher {
    sessions_dir: PathBuf,
    max_chars: usize,
    files: HashMap<PathBuf, FileState>,
}

impl DshWatcher {
    pub fn new(sessions_dir: impl Into<PathBuf>, max_chars: usize) -> Self {
        Self {
            sessions_dir: sessions_dir.into(),
            max_chars,
            files: HashMap::new(),
        }
    }

    /// The desktop discards historical notifications. Record file boundaries
    /// without decompressing any old logs until one of them actually changes.
    pub fn prime(&mut self) -> Result<(), DshError> {
        let mut paths = Vec::new();
        session_files(&self.sessions_dir, &mut paths)?;
        for path in paths {
            if let Ok(metadata) = path.metadata()
                && let Ok(modified) = metadata.modified()
            {
                self.files.insert(
                    path,
                    FileState {
                        modified,
                        size: metadata.len(),
                        last_reply: None,
                        primed: true,
                    },
                );
            }
        }
        Ok(())
    }

    pub fn scan(&mut self) -> Result<Vec<DshNotification>, DshError> {
        let mut paths = Vec::new();
        match session_files(&self.sessions_dir, &mut paths) {
            Ok(()) => {}
            Err(error)
                if error.kind() == io::ErrorKind::NotFound && !self.sessions_dir.exists() => {}
            Err(error) => return Err(error.into()),
        }
        paths.sort();
        self.files
            .retain(|path, _| paths.binary_search(path).is_ok());
        let mut notifications = Vec::new();
        for path in paths {
            if let Err(error) = self.scan_file(&path, &mut notifications) {
                tracing::debug!(path = %path.display(), %error, "session log will be retried");
            }
        }
        notifications.sort_by(|left, right| left.timestamp.total_cmp(&right.timestamp));
        Ok(notifications)
    }

    fn scan_file(
        &mut self,
        path: &Path,
        notifications: &mut Vec<DshNotification>,
    ) -> Result<(), DshError> {
        let metadata = path.metadata()?;
        let modified = metadata.modified()?;
        let size = metadata.len();
        let old = self.files.get(path);
        if old.is_some_and(|state| state.modified == modified && state.size == size) {
            return Ok(());
        }
        let reader = session_reader(path, size)?;
        // Recover the pre-start checkpoint only for an appended file. A
        // truncated, replaced or initially incomplete log emits its latest reply.
        let previous = match old {
            Some(state) if !state.primed => Some(state.last_reply),
            Some(state) if size > state.size => {
                let mut last = None;
                session_reader(path, state.size)
                    .and_then(|reader| {
                        visit_jsonl(reader, |index, record| {
                            if assistant_text(&record).is_some() {
                                last = Some(reply_key(index, &record));
                            }
                        })
                    })
                    .ok()
                    .map(|_| last)
            }
            _ => None,
        };
        let checkpoint = previous.flatten();
        let mut following = previous == Some(None);
        let mut pending = Vec::new();
        let mut last_reply = None;
        let mut header = None;
        let mut newest_title = None;
        let modified_s = modified
            .duration_since(UNIX_EPOCH)
            .map_or(0., |d| d.as_secs_f64());
        visit_jsonl(reader, |index, record| {
            if header.is_none() && record["type"] == "session" {
                header = Some((
                    non_empty(&record["id"]).map(str::to_owned),
                    non_empty(&record["title"]).map(str::to_owned),
                ));
            }
            if record["type"] == "session/title"
                && let Some(t) = non_empty(&record["data"]["title"])
            {
                newest_title = Some(t.to_owned());
            }
            if let Some(text) = assistant_text(&record) {
                last_reply = Some(reply_key(index, &record));
                if !following {
                    pending.clear();
                }
                if checkpoint == last_reply {
                    following = true;
                    return;
                }
                let timestamp = record["time"]
                    .as_f64()
                    .map(|ms| ms / 1000.)
                    .or_else(|| record["timestamp"].as_f64())
                    .unwrap_or(modified_s);
                pending.push((truncate(&text, self.max_chars), timestamp));
            }
        })?;
        let (id, title) = header.unwrap_or_default();
        let session_id = id
            .as_deref()
            .or_else(|| {
                path.parent()?
                    .file_name()?
                    .to_str()
                    .filter(|name| name.starts_with("session-"))
            })
            .or_else(|| path.file_stem()?.to_str())
            .unwrap_or_default();
        let title = newest_title
            .or(title)
            .unwrap_or_else(|| "DeepSeek".to_owned());
        notifications.extend(
            pending
                .into_iter()
                .map(|(body, timestamp)| DshNotification {
                    session_id: session_id.to_owned(),
                    title: title.clone(),
                    body,
                    timestamp,
                }),
        );
        self.files.insert(
            path.to_owned(),
            FileState {
                modified,
                size,
                last_reply,
                primed: false,
            },
        );
        Ok(())
    }
}

fn session_reader(path: &Path, size: u64) -> Result<Box<dyn BufRead>, DshError> {
    let file = fs::File::open(path)?.take(size);
    if path.extension().is_some_and(|ext| ext == "jsonl") {
        Ok(Box::new(BufReader::new(file)))
    } else {
        Ok(Box::new(BufReader::new(zstd::stream::read::Decoder::new(
            file,
        )?)))
    }
}

fn reply_key(index: usize, record: &Value) -> (usize, u64) {
    let mut hash = DefaultHasher::new();
    record.hash(&mut hash);
    (index, hash.finish())
}

fn session_files(dir: &Path, paths: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            session_files(&path, paths)?;
        } else if kind.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| matches!(ext, "zst" | "zstd" | "jsonl"))
        {
            paths.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_concatenated_zstd_frames_and_truncates_utf8() {
        let first = json!({"role":"assistant", "content":"旧回答"});
        let latest = json!({"type":"assistant/message", "data":{"message":{"content":[
            {"type":"thinking", "text":"hidden"}, {"type":"text", "text":"你好世界🌏"}
        ]}}});
        let empty = json!({"role":"assistant", "content":" \n"});
        let user = json!({"role":"user", "content":"问题"});
        let mut compressed =
            zstd::stream::encode_all(format!("{first}\r\n\n").as_bytes(), 1).unwrap();
        compressed.extend(
            zstd::stream::encode_all(format!("{latest}\n{empty}\n{user}").as_bytes(), 1).unwrap(),
        );
        let records = decode_zstd_jsonl(&compressed).unwrap();
        assert_eq!(records, [first, latest, empty, user]);
        assert_eq!(
            extract_latest_assistant_reply(&records, 3).as_deref(),
            Some("你好世")
        );
        assert_eq!(
            extract_latest_assistant_reply(&records, 5).as_deref(),
            Some("你好世界🌏")
        );
        assert_eq!(
            extract_latest_assistant_reply(&records, 0).as_deref(),
            Some("")
        );
        assert_eq!(extract_latest_assistant_reply(&records[2..], 20), None);
    }

    #[test]
    fn reports_corrupt_zstd_and_json_line_numbers() {
        assert!(matches!(
            decode_zstd_jsonl(b"invalid"),
            Err(DshError::Io(_))
        ));
        let compressed = zstd::stream::encode_all(&b"{}\n\n{broken}\n"[..], 1).unwrap();
        assert!(matches!(
            decode_zstd_jsonl(&compressed),
            Err(DshError::Json { line: 3, .. })
        ));
    }

    #[test]
    fn scans_nested_sessions_and_emits_only_new_replies() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join(format!(
                "dsh-test-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let folder = root.join("workspace/session-example");
        let mut watcher = DshWatcher::new(&root, 4);
        assert!(watcher.scan().unwrap().is_empty());
        fs::create_dir_all(&folder).unwrap();
        let log = folder.join("session.v4.jsonl.zstd");
        let prior = concat!(
            "{\"type\":\"session\",\"id\":\"test-id\"}\n",
            "{\"type\":\"session/title\",\"data\":{\"title\":\"Test\"}}\n",
            "{\"role\":\"assistant\",\"content\":\"historical\",\"time\":1000}\n",
            "{\"role\":\"assistant\",\"content\":\"初次回答\",\"time\":2000}\n",
        );
        let mut bytes = zstd::stream::encode_all(prior.as_bytes(), 1).unwrap();
        fs::write(&log, &bytes).unwrap();
        assert_eq!(
            watcher.scan().unwrap(),
            [DshNotification {
                session_id: "test-id".into(),
                title: "Test".into(),
                body: "初次回答".into(),
                timestamp: 2.0,
            }]
        );
        assert!(watcher.scan().unwrap().is_empty());
        let update = zstd::stream::encode_all(
            "{\"role\":\"assistant\",\"content\":\"初次回答\",\"time\":4000}\n".as_bytes(),
            1,
        )
        .unwrap();
        let mut desktop = DshWatcher::new(&root, 4);
        desktop.prime().unwrap();
        assert!(desktop.scan().unwrap().is_empty());
        let original_size = bytes.len();
        bytes.extend(&update);
        fs::write(&log, &bytes[..original_size + 5]).unwrap();
        assert!(watcher.scan().unwrap().is_empty());
        fs::write(&log, &bytes).unwrap();
        fs::write(
            root.join("plain.jsonl"),
            "{\"role\":\"assistant\",\"content\":\"Hello\",\"timestamp\":3.5}",
        )
        .unwrap();
        let notifications = watcher.scan().unwrap();
        assert_eq!(desktop.scan().unwrap(), notifications);
        assert_eq!(notifications.len(), 2);
        assert_eq!(notifications[0].session_id, "plain");
        assert_eq!(notifications[0].body, "Hell");
        assert_eq!(notifications[1].body, "初次回答");
        assert_eq!(notifications[1].timestamp, 4.0);
        assert!(watcher.scan().unwrap().is_empty());

        // Two appended records must survive a malformed partial write and
        // a subsequent valid retry. Replacement logs emit only the latest reply.
        let plain = root.join("plain.jsonl");
        let previous = fs::read_to_string(&plain).unwrap();
        let mut desktop = DshWatcher::new(&root, 4);
        desktop.prime().unwrap();
        let appended = format!(
            "{previous}\n{{\"role\":\"assistant\",\"content\":\"B\"}}\n{{\"role\":\"assistant\",\"content\":\"C\"}}"
        );
        fs::write(&plain, &appended[..appended.len() - 1]).unwrap();
        assert!(watcher.scan().unwrap().is_empty());
        fs::write(&plain, appended).unwrap();
        let added = watcher.scan().unwrap();
        assert_eq!(desktop.scan().unwrap(), added);
        assert_eq!(
            added.iter().map(|n| n.body.as_str()).collect::<Vec<_>>(),
            ["B", "C"]
        );
        fs::write(&plain,"{\"role\":\"assistant\",\"content\":\"D\"}\n{\"role\":\"assistant\",\"content\":\"E\"}").unwrap();
        let replaced = watcher.scan().unwrap();
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].body, "E");
    }
}
