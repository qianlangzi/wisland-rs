use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};

const TEXT_MAX: usize = 20_000;
const CF_UNICODETEXT: u32 = 13;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> String {
    NEXT_ID.fetch_add(1, Ordering::Relaxed).to_string()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipboardItem {
    #[serde(skip, default = "next_id")]
    pub id: String,
    pub kind: String,
    pub text: String,
    pub image_path: String,
    pub time: f64,
    pub pinned: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ClipboardStore {
    items: Vec<ClipboardItem>,
}

impl ClipboardStore {
    pub fn load(path: &Path) -> Self {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        let temp = path.with_extension(format!("{}.{}.tmp", std::process::id(), next_id()));
        let mut file = fs::File::create_new(&temp)?;
        let result = file.write_all(&bytes);
        drop(file);
        let result = result.and_then(|()| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    /// Returns whether the text was added or refreshed in history.
    pub fn push_text(&mut self, text: &str, max_items: usize) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let end = text
            .char_indices()
            .nth(TEXT_MAX)
            .map_or(text.len(), |(index, _)| index);
        let text = &text[..end];
        let existing = self
            .items
            .iter()
            .position(|item| item.kind == "text" && item.text == text);
        let item = existing.map_or_else(
            || ClipboardItem {
                id: next_id(),
                kind: "text".into(),
                text: text.into(),
                image_path: String::new(),
                time: 0.0,
                pinned: false,
            },
            |index| self.items.remove(index),
        );
        let kept = item.pinned || max_items != 0;
        if kept {
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64();
            self.items.insert(0, ClipboardItem { time, ..item });
        }
        let mut unpinned = 0;
        self.items.retain(|item| {
            if item.pinned {
                return true;
            }
            unpinned += 1;
            unpinned <= max_items
        });
        kept
    }

    pub fn toggle_pin(&mut self, id: &str) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.pinned = !item.pinned;
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.items.retain(|item| item.id != id);
    }

    pub fn items(&self) -> &[ClipboardItem] {
        &self.items
    }
}

pub fn is_excluded_format_name(name: &str) -> bool {
    [
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
        "CanIncludeInClipboardHistory",
    ]
    .iter()
    .any(|format| name.eq_ignore_ascii_case(format))
}

struct OpenClipboardGuard;

impl OpenClipboardGuard {
    fn open(owner: HWND) -> Option<Self> {
        unsafe { OpenClipboard(owner) }.ok()?;
        Some(Self)
    }
}

impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

pub fn read_clipboard_text() -> Option<String> {
    let _clipboard = OpenClipboardGuard::open(HWND::default())?;
    let memory = HGLOBAL(unsafe { GetClipboardData(CF_UNICODETEXT) }.ok()?.0);
    let len = unsafe { GlobalSize(memory) } / size_of::<u16>();
    if len == 0 || len > isize::MAX as usize / size_of::<u16>() {
        return None;
    }
    let ptr = unsafe { GlobalLock(memory) }.cast::<u16>();
    if ptr.is_null() {
        return None;
    }
    let units = unsafe { std::slice::from_raw_parts(ptr, len) };
    let text = units
        .iter()
        .position(|unit| *unit == 0)
        .map(|end| String::from_utf16_lossy(&units[..end]));
    let _ = unsafe { GlobalUnlock(memory) };
    text
}

struct ClipboardOwner(HWND);

impl Drop for ClipboardOwner {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

pub fn write_clipboard_text(text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    if units[..units.len() - 1].contains(&0) {
        return false;
    }
    let Ok(owner) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::w!("STATIC"),
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            None,
            None,
        )
    }) else {
        return false;
    };
    let owner = ClipboardOwner(owner);
    let Some(_clipboard) = OpenClipboardGuard::open(owner.0) else {
        return false;
    };
    let Ok(memory) = (unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(units.as_slice())) }) else {
        return false;
    };
    let ptr = unsafe { GlobalLock(memory) }.cast::<u16>();
    if !ptr.is_null() {
        unsafe { ptr.copy_from_nonoverlapping(units.as_ptr(), units.len()) };
        let _ = unsafe { GlobalUnlock(memory) };
        if unsafe {
            EmptyClipboard().and_then(|()| SetClipboardData(CF_UNICODETEXT, HANDLE(memory.0)))
        }
        .is_ok()
        {
            return true;
        }
    }
    let _ = unsafe { GlobalFree(memory) };
    false
}

pub fn send_ctrl_v() {
    fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    }

    let mut sequence = Vec::with_capacity(10);
    for modifier in [VK_LSHIFT, VK_RSHIFT, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN] {
        if unsafe { GetAsyncKeyState(i32::from(modifier.0)) } < 0 {
            let flags = if [VK_RMENU, VK_LWIN, VK_RWIN].contains(&modifier) {
                KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY
            } else {
                KEYEVENTF_KEYUP
            };
            sequence.push(key(modifier, flags));
        }
    }
    sequence.extend([
        key(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        key(VK_V, KEYBD_EVENT_FLAGS(0)),
        key(VK_V, KEYEVENTF_KEYUP),
        key(VK_CONTROL, KEYEVENTF_KEYUP),
    ]);
    unsafe { SendInput(&sequence, size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn round_trips_python_history_schema() -> io::Result<()> {
        let path = std::env::temp_dir().join(format!(
            "wisland-clipboard-{}-{}.json",
            std::process::id(),
            next_id()
        ));
        let input = json!({"items": [
            {"kind":"text", "text":"世界", "image_path":"", "time":1234.25, "pinned":true},
            {"kind":"image", "text":"", "image_path":"clips/image.png", "time":1233.0, "pinned":false}
        ]});
        fs::write(&path, serde_json::to_vec(&input)?)?;
        let store = ClipboardStore::load(&path);
        assert_eq!(store.items().len(), 2);
        assert_ne!(store.items()[0].id, store.items()[1].id);
        store.save(&path)?;
        let persisted = fs::read(&path);
        fs::remove_file(&path)?;
        assert_eq!(serde_json::from_slice::<Value>(&persisted?)?, input);
        Ok(())
    }

    #[test]
    fn refreshes_duplicates_and_evicts_only_unpinned_items() {
        let mut store = ClipboardStore::default();
        assert!(store.push_text("keep", 1));
        let id = store.items()[0].id.clone();
        store.toggle_pin(&id);
        assert!(store.push_text("evicted", 1));
        assert!(store.push_text("new", 1));
        assert!(store.push_text("keep", 1));
        assert_eq!(
            store
                .items()
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["keep", "new"]
        );
        assert_eq!(store.items()[0].id, id);
        assert!(store.items()[0].pinned);
        assert!(!store.push_text("discard", 0));
        assert_eq!(store.items().len(), 1);
        store.remove(&id);
        assert!(store.items().is_empty());
    }

    #[test]
    fn truncates_unicode_before_deduplication() {
        let mut store = ClipboardStore::default();
        let prefix = "🦀".repeat(TEXT_MAX);
        assert!(store.push_text(&format!("{prefix}A"), 3));
        let id = store.items()[0].id.clone();
        assert!(store.push_text(&format!("{prefix}B"), 3));
        assert!(!store.push_text(" \n\t", 3));
        assert_eq!(store.items().len(), 1);
        assert_eq!(store.items()[0].text, prefix);
        assert_eq!(store.items()[0].id, id);
    }

    #[test]
    fn recognizes_excluded_format_names() {
        for name in [
            "ExcludeClipboardContentFromMonitorProcessing",
            "clipboard viewer ignore",
            "CanIncludeInClipboardHistory",
        ] {
            assert!(is_excluded_format_name(name));
        }
        assert!(!is_excluded_format_name("CF_UNICODETEXT"));
    }
}
