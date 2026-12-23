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
    last_snapshot: Option<(DatabaseStamp, std::time::Instant)>,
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
            last_snapshot: None,
        }
    }

    pub fn poll(&mut self) -> Vec<NotificationItem> {
        let stamp = database_stamp(&self.path).ok();
        if let Some((previous, at)) = &self.last_snapshot
            && stamp.as_ref() == Some(previous)
            && at.elapsed() < std::time::Duration::from_secs(20)
        {
            return Vec::new();
        }
        let Some(notes) = self.read() else {
            self.last_snapshot = None;
            return Vec::new();
        };
        self.last_snapshot = stamp.map(|s| (s, std::time::Instant::now()));
        notes
    }

    fn read(&mut self) -> Option<Vec<NotificationItem>> {
        let snapshot = Snapshot::new().ok()?;
        let path = snapshot.0.join("snapshot.db");
        let mut copied = false;
        for attempt in 0..3u64 {
            match copy_snapshot(&self.path, &path) {
                Ok(()) => {
                    copied = true;
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock && attempt < 2 => {
                    let _ = fs::remove_file(&path);
                    let _ = fs::remove_file(sidecar(&path, "-wal"));
                    std::thread::sleep(std::time::Duration::from_millis(80));
                }
                Err(_) => return None,
            }
        }
        if !copied {
            return None;
        }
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
        if sender.is_empty() && body.is_empty() {
            return None;
        }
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

fn stamp(path: &Path) -> io::Result<Option<(u64, SystemTime)>> {
    match fs::metadata(path) {
        Ok(info) => Ok(Some((info.len(), info.modified()?))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(PartialEq)]
struct DatabaseStamp {
    db: Option<(u64, SystemTime)>,
    wal: Option<(u64, SystemTime)>,
    header: [u8; 48],
}

fn database_stamp(source: &Path) -> io::Result<DatabaseStamp> {
    // Windows can defer mtimes while the writer holds the WAL open. SQLite
    // also updates the wal-index header on commit, including for reused pages.
    use std::io::Read;
    let wal = stamp(&sidecar(source, "-wal"))?;
    let mut header = [0; 48];
    let path = if wal.is_some() {
        sidecar(source, "-shm")
    } else {
        source.to_owned()
    };
    File::open(path)?.read_exact(&mut header)?;
    Ok(DatabaseStamp {
        db: stamp(source)?,
        wal,
        header,
    })
}

/// Copies the main file and WAL with shared file handles, without opening the live DB in SQLite.
fn copy_snapshot(source: &Path, target: &Path) -> io::Result<()> {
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

// ---------------- Native HWND / Popup / App Activation helpers ----------------

pub fn exe_path_of_pid(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::PWSTR;
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

pub fn exe_name_of_hwnd(hwnd: isize) -> String {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    if hwnd == 0 {
        return String::new();
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid));
    }
    exe_path_of_pid(pid)
        .and_then(|p| {
            Path::new(&p)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
        })
        .unwrap_or_default()
}

pub fn foreground_exe_name() -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let fg = unsafe { GetForegroundWindow() };
    exe_name_of_hwnd(fg.0 as isize)
}

fn is_tray_window_class(class_lower: &str) -> bool {
    matches!(
        class_lower,
        "shell_traywnd"
            | "shell_secondarytraywnd"
            | "notifyiconoverflowwindow"
            | "toplevelwindowforoverflowxamlisland"
            | "traynotifywnd"
    )
}

fn window_class_lower(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    if hwnd.is_invalid() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len]).to_ascii_lowercase()
}

/// Returns true when the user is currently hovering or interacting with the Windows
/// taskbar tray or tray overflow flyout (where hovering IM icons shows unread previews).
pub fn cursor_in_system_tray() -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, WindowFromPoint,
    };
    unsafe {
        let fg = GetForegroundWindow();
        let fg_cls = window_class_lower(fg);
        if matches!(
            fg_cls.as_str(),
            "notifyiconoverflowwindow" | "toplevelwindowforoverflowxamlisland"
        ) {
            return true;
        }
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            let under = WindowFromPoint(pt);
            if !under.is_invalid() {
                if is_tray_window_class(&window_class_lower(under)) {
                    return true;
                }
                let root = GetAncestor(under, GA_ROOT);
                if !root.is_invalid() && is_tray_window_class(&window_class_lower(root)) {
                    return true;
                }
            }
        }
        false
    }
}

/// Filters `HSHELL_FLASH` events to genuine background chat windows, ignoring tray-hover
/// preview popups (`WS_EX_TOOLWINDOW` / `WS_EX_NOACTIVATE`), foreground windows, and
/// flashes triggered while the user is interacting with the system tray.
pub fn is_shell_flash_candidate(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, IsWindow, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW,
    };
    if hwnd == 0 || cursor_in_system_tray() {
        return false;
    }
    let h = HWND(hwnd as *mut _);
    unsafe {
        let fg = GetForegroundWindow();
        if !IsWindow(h).as_bool() || fg == h {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)) != 0 {
            return false;
        }
        if !fg.0.is_null() {
            let fg_exe = exe_name_of_hwnd(fg.0 as isize);
            if !fg_exe.is_empty() && fg_exe == exe_name_of_hwnd(hwnd) {
                return false;
            }
        }
    }
    true
}

/// Enumerates visible bottom-right notification popups belonging to Electron IM apps
/// (Feishu / Lark / DingTalk) that draw custom popups instead of Windows toasts.
pub fn scan_notify_popups() -> Vec<(isize, String)> {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetWindowLongPtrW, GetWindowRect,
        GetWindowTextW, IsWindowVisible, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    const POPUP_EXES: &[&str] = &["feishu.exe", "lark.exe", "dingtalk.exe"];
    struct ScanCtx {
        fg_exe: String,
        found: Vec<(isize, String)>,
    }
    let mut ctx = ScanCtx {
        fg_exe: foreground_exe_name(),
        found: Vec::new(),
    };

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if (style & WS_POPUP.0) == 0
                || (ex & WS_EX_TOOLWINDOW.0) == 0
                || (ex & WS_EX_TOPMOST.0) == 0
            {
                return BOOL(1);
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                return BOOL(1);
            }
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            if !(160..=900).contains(&w) || !(40..=600).contains(&h) {
                return BOOL(1);
            }
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if hmon.is_invalid() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
                return BOOL(1);
            }
            let work = mi.rcWork;
            if r.right < work.right - 300
                || r.right > work.right + 8
                || r.bottom < work.bottom - 300
                || r.bottom > work.bottom + 8
            {
                return BOOL(1);
            }
            let ctx = &mut *(lparam.0 as *mut ScanCtx);
            let exe = exe_name_of_hwnd(hwnd.0 as isize);
            if !POPUP_EXES.contains(&exe.as_str()) || exe == ctx.fg_exe {
                return BOOL(1);
            }
            if exe == "feishu.exe" || exe == "lark.exe" {
                let mut cls = [0u16; 128];
                let clen = GetClassNameW(hwnd, &mut cls) as usize;
                let cls_s = String::from_utf16_lossy(&cls[..clen]).to_ascii_lowercase();
                if !cls_s.starts_with("chrome_widgetwin") {
                    return BOOL(1);
                }
                let mut title = [0u16; 256];
                let tlen = GetWindowTextW(hwnd, &mut title) as usize;
                if !String::from_utf16_lossy(&title[..tlen]).trim().is_empty() {
                    return BOOL(1);
                }
            }
            ctx.found.push((hwnd.0 as isize, exe));
            BOOL(1)
        }
    }

    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM((&mut ctx as *mut ScanCtx) as isize));
    }
    ctx.found
}

/// Executables that spawn a separate login window instead of focusing an existing
/// tray-resident instance when launched a second time.
fn is_multi_instance_exe(path: &str) -> bool {
    let base = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(base.as_str(), "qq.exe" | "weixin.exe" | "wechat.exe")
}

/// Run on a blocking worker: tray hotkeys are asynchronous and may take time
/// to produce a real window. Never join another program's input queue.
pub fn open_or_focus_app(
    configured_path: &str,
    candidate_exes: &[&str],
    restore_hotkey: Option<&str>,
) -> bool {
    let mut targets: Vec<String> = candidate_exes
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let cfg_expanded = crate::clash_launch::expand_env_vars(configured_path.trim());
    if let Some(base) = Path::new(&cfg_expanded)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        && base.ends_with(".exe")
        && !targets.contains(&base)
    {
        targets.insert(0, base);
    }

    if targets.is_empty() && cfg_expanded.is_empty() {
        return false;
    }

    // Once a visible or minimized target is found, never send a toggle
    // hotkey as a fallback. A delayed activation could otherwise hide it again.
    if let Some(hwnd) = find_app_window(&targets, true) {
        return activate_window(hwnd, &targets, false);
    }
    if let Some(running_path) = find_running_exe_path(&targets) {
        // The window may have appeared while we were looking up the process.
        if let Some(hwnd) = find_app_window(&targets, true) {
            return activate_window(hwnd, &targets, false);
        }
        if let Some(spec) = restore_hotkey.filter(|s| !s.trim().is_empty())
            && send_hotkey_chord(spec)
        {
            // Let the application perform its own tray restore. Do not force
            // a hidden Qt helper visible or launch a second client on timeout.
            for delay in [40, 60, 90, 120, 160, 200, 240] {
                std::thread::sleep(std::time::Duration::from_millis(delay));
                if let Some(hwnd) = find_app_window(&targets, true) {
                    return activate_window(hwnd, &targets, false);
                }
            }
            return false;
        }
        if is_multi_instance_exe(&running_path) {
            return false;
        }
        if let Some(hwnd) = find_app_window(&targets, false) {
            return activate_window(hwnd, &targets, true);
        }
        return crate::clash_launch::launch_app(&running_path);
    }

    if !cfg_expanded.is_empty() && crate::clash_launch::launch_app(&cfg_expanded) {
        return true;
    }
    targets
        .iter()
        .any(|exe| crate::clash_launch::launch_app(exe))
}

fn is_helper_class(class: &str) -> bool {
    class.contains("trayicon")
        || class.contains("messagewindow")
        || class.contains("tooltip")
        || matches!(class, "#32768" | "sysshadow" | "ime" | "msctfime ui")
}

/// Match named application windows only. In particular, a minimized WeChat
/// window can be just 314 x 50 while its invisible tray helper is 2304 x 1403.
fn find_app_window(exes: &[String], visible: bool) -> Option<isize> {
    use windows::Win32::{
        Foundation::{BOOL, HWND, LPARAM, RECT},
        UI::{
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, GetWindowRect,
                GetWindowTextLengthW, IsIconic, IsWindowVisible, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW,
            },
        },
    };
    struct Search<'a> {
        exes: &'a [String],
        visible: bool,
        best: Option<(isize, (bool, bool, i64))>,
    }

    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        let search = unsafe { &mut *(param.0 as *mut Search<'_>) };
        unsafe {
            if IsWindowVisible(hwnd).as_bool() != search.visible
                || !IsWindowEnabled(hwnd).as_bool()
                || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32
                    & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)
                    != 0
            {
                return true.into();
            }
            let exe = exe_name_of_hwnd(hwnd.0 as isize);
            if !search.exes.contains(&exe)
                || (!search.visible && is_multi_instance_exe(&exe))
                || is_helper_class(&window_class_lower(hwnd))
                || GetWindowTextLengthW(hwnd) == 0
            {
                return true.into();
            }
            let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
            let app_window = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_APPWINDOW.0 != 0;
            // A modal dialog is the only usable target while its owner is disabled.
            let modal = !owner.is_invalid() && !IsWindowEnabled(owner).as_bool();
            if !owner.is_invalid() && !modal && !app_window {
                return true.into();
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return true.into();
            }
            let w = i64::from(rect.right) - i64::from(rect.left);
            let h = i64::from(rect.bottom) - i64::from(rect.top);
            let minimized = IsIconic(hwnd).as_bool();
            if !minimized && !modal && (w < 160 || h < 120) {
                return true.into();
            }
            let score = (
                modal,
                app_window,
                if minimized { 0 } else { w.saturating_mul(h) },
            );
            if search.best.is_none_or(|(_, previous)| score > previous) {
                search.best = Some((hwnd.0 as isize, score));
            }
        }
        true.into()
    }

    let mut search = Search {
        exes,
        visible,
        best: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(visit),
            LPARAM(std::ptr::from_mut(&mut search) as isize),
        );
    }
    search.best.map(|(hwnd, _)| hwnd)
}

fn find_running_exe_path(exes: &[String]) -> Option<String> {
    use windows::Win32::System::ProcessStatus::EnumProcesses;
    let mut pids = vec![0u32; 2048];
    let mut needed = 0u32;
    let ok = unsafe {
        EnumProcesses(
            pids.as_mut_ptr(),
            (pids.len() * std::mem::size_of::<u32>()) as u32,
            &mut needed,
        )
        .is_ok()
    };
    if !ok {
        return None;
    }
    let count = (needed as usize / std::mem::size_of::<u32>()).min(pids.len());
    for &pid in &pids[..count] {
        if let Some(path) = exe_path_of_pid(pid)
            && let Some(base) = Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
            && exes.iter().any(|t| t == &base)
        {
            return Some(path);
        }
    }
    None
}

fn activate_window(hwnd: isize, targets: &[String], allow_hidden: bool) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, SW_RESTORE,
        SW_SHOW, SetForegroundWindow, ShowWindowAsync,
    };
    let h = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(h).as_bool()
            || !targets.contains(&exe_name_of_hwnd(hwnd))
            || IsHungAppWindow(h).as_bool()
            || is_helper_class(&window_class_lower(h))
        {
            return false;
        }
        if !IsWindowVisible(h).as_bool() {
            if !allow_hidden || is_multi_instance_exe(&exe_name_of_hwnd(hwnd)) {
                return false;
            }
            let _ = ShowWindowAsync(h, SW_SHOW);
        } else if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        // Activation across input queues is asynchronous. Observe completion
        // without AttachThreadInput, synchronous ShowWindow or a second hotkey.
        if GetForegroundWindow() != h {
            let _ = SetForegroundWindow(h);
        }
        for delay in [0, 20, 40, 80, 120, 160] {
            if delay > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            if GetForegroundWindow() == h && !IsIconic(h).as_bool() && IsWindowVisible(h).as_bool()
            {
                return true;
            }
        }
    }
    false
}

fn restore_keys(
    spec: &str,
) -> Option<Vec<windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY>> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT,
    };
    let mut keys = Vec::new();
    let mut trigger = None;
    for part in spec.split('+').map(str::trim) {
        let key = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => VK_CONTROL,
            "alt" => VK_MENU,
            "shift" => VK_SHIFT,
            "win" => VK_LWIN,
            token if trigger.is_none() => {
                let (_, vk) = crate::parse_hotkey(token)?;
                if !token.is_ascii()
                    || token.len() > 1 && token != "space" && !(0x70..=0x87).contains(&vk)
                {
                    return None;
                }
                trigger = Some(VIRTUAL_KEY(vk.try_into().ok()?));
                continue;
            }
            _ => return None,
        };
        if keys.contains(&key) || trigger.is_some() {
            return None;
        }
        keys.push(key);
    }
    if keys.is_empty() {
        return None;
    }
    keys.push(trigger?);
    Some(keys)
}

fn send_hotkey_chord(spec: &str) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    let Some(keys) = restore_keys(spec) else {
        return false;
    };
    // Never release a physical modifier held by the user.
    if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
    {
        return false;
    }
    let make = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    };
    let mut inputs: Vec<INPUT> = keys.iter().map(|&k| make(k, false)).collect();
    inputs.extend(keys.iter().rev().map(|&k| make(k, true)));
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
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
            (4, 10, 116444736040000000, 'tile', '<text>not a toast</text>'),
            (5, 10, 116444736050000000, 'toast', '<toast></toast>');")?;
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
        assert_eq!(poller.last_id, Some(5));
        assert_eq!(poller.last_order, Some(116444736050000000));
        assert!(poller.poll().is_empty());
        Ok(())
    }

    #[test]
    fn wechat_tray_helpers_are_never_activation_targets() {
        for name in [
            "qt51514wxtrayiconmessagewindowclass",
            "qt6systemtrayiconswindow",
            "messagewindow",
            "tooltips_class32",
        ] {
            assert!(is_helper_class(name));
        }
        for name in [
            "qt51514qwindowicon",
            "wechatmainwndforpc",
            "chrome_widgetwin_1",
        ] {
            assert!(!is_helper_class(name));
        }
    }

    #[test]
    fn native_minimized_app_wins_over_a_big_tray_helper() {
        let _guard = crate::NATIVE_WINDOW_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use windows::{
            Win32::{
                Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
                System::LibraryLoader::GetModuleHandleW,
                UI::WindowsAndMessaging::*,
            },
            core::w,
        };
        unsafe extern "system" fn fixture_proc(
            hwnd: HWND,
            msg: u32,
            w: WPARAM,
            l: LPARAM,
        ) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
        struct Fixture(HWND);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }

        let instance = HINSTANCE(unsafe { GetModuleHandleW(None).unwrap() }.0);
        let create = |class, w, h| unsafe {
            let _ = RegisterClassW(&WNDCLASSW {
                hInstance: instance,
                lpfnWndProc: Some(fixture_proc),
                lpszClassName: class,
                ..Default::default()
            });
            Fixture(
                CreateWindowExW(
                    WS_EX_APPWINDOW,
                    class,
                    w!("Wisland activation fixture"),
                    WS_OVERLAPPEDWINDOW,
                    -20000,
                    -20000,
                    w,
                    h,
                    None,
                    None,
                    instance,
                    None,
                )
                .unwrap(),
            )
        };
        // All HWNDs belong to the test process. No hotkeys or input to real apps.
        let tray = create(w!("Qt51514WxTrayIconMessageWindowClass"), 2304, 1403);
        let main = create(w!("WislandMockChatMain"), 680, 450);
        let names = [exe_name_of_hwnd(main.0.0 as isize)];
        assert_ne!(names[0], "");
        assert_eq!(find_app_window(&names, false), Some(main.0.0 as isize));
        unsafe {
            let _ = ShowWindow(main.0, SW_SHOWMINNOACTIVE);
            assert!(IsIconic(main.0).as_bool());
            assert_eq!(find_app_window(&names, true), Some(main.0.0 as isize));
            assert!(!IsWindowVisible(tray.0).as_bool());
            // Even if the helper appears, it can never steal the click.
            let _ = ShowWindow(tray.0, SW_SHOWNOACTIVATE);
            assert_eq!(find_app_window(&names, true), Some(main.0.0 as isize));
            assert!(!activate_window(tray.0.0 as isize, &names, true));
        }
    }

    #[test]
    fn restore_requires_one_complete_hotkey() {
        assert_eq!(restore_keys("Ctrl + Alt + W").unwrap().len(), 3);
        assert_eq!(restore_keys("Shift+F12").unwrap().len(), 2);
        for invalid in [
            "W",
            "Ctrl+Alt",
            "Ctrl+Alt+?",
            "Alt+W+Z",
            "Ctrl+Ctrl+W",
            "Win+F99",
        ] {
            assert!(restore_keys(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn identifies_multi_instance_im_exes_and_tray_classes() {
        assert!(is_multi_instance_exe(
            r"C:\Program Files\Tencent\QQNT\QQ.exe"
        ));
        assert!(is_multi_instance_exe(
            r"C:\Program Files\Tencent\Weixin\Weixin.exe"
        ));
        assert!(is_multi_instance_exe("WeChat.exe"));
        assert!(!is_multi_instance_exe(
            r"C:\Program Files\Feishu\Feishu.exe"
        ));
        assert!(!is_multi_instance_exe("DingTalk.exe"));
        assert!(is_tray_window_class("shell_traywnd"));
        assert!(is_tray_window_class("toplevelwindowforoverflowxamlisland"));
        assert!(is_tray_window_class("notifyiconoverflowwindow"));
        assert!(!is_tray_window_class("chrome_widgetwin_1"));
    }
}
