use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_V,
};
use windows::Win32::UI::Shell::HDROP;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};

const TEXT_MAX: usize = 20_000;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIB: u32 = 8;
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
    #[serde(skip)]
    removed_images: Vec<String>,
}

impl ClipboardStore {
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension(format!("{}.{}.tmp", std::process::id(), next_id()));
        let mut file = fs::File::create_new(&temp)?;
        let result = file.write_all(&bytes);
        drop(file);
        let result = result.and_then(|()| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result?;
        self.cleanup_images(path);
        Ok(())
    }

    // Commit the new index before unlinking any of its previous images.
    fn cleanup_images(&mut self, path: &Path) {
        if self.removed_images.is_empty() {
            return;
        }
        let Some(root) = path
            .parent()
            .and_then(|p| fs::canonicalize(p.join("clips")).ok())
        else {
            return;
        };
        self.removed_images.retain(|old| {
            let Some(name) = Path::new(old).file_name() else {
                return false;
            };
            let file = root.join(name);
            let owned = file
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix("wisland-"))
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                && matches!(
                    file.extension().and_then(|s| s.to_str()),
                    Some("png" | "bmp")
                );
            if !owned
                || self.items.iter().any(|item| {
                    Path::new(&item.image_path)
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
            {
                return false;
            }
            fs::remove_file(file).is_err_and(|e| e.kind() != io::ErrorKind::NotFound)
        });
    }

    fn retain_items(&mut self, mut keep: impl FnMut(&ClipboardItem) -> bool) {
        self.items.retain(|item| {
            let retained = keep(item);
            if !retained && item.kind == "image" {
                self.removed_images.push(item.image_path.clone());
            }
            retained
        });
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
        self.push_item("text", &text[..end], "", max_items)
    }

    pub fn push_image(
        &mut self,
        path: &Path,
        extension: &str,
        bytes: &[u8],
        max_items: usize,
    ) -> io::Result<bool> {
        if !matches!(extension, "png" | "bmp") || bytes.is_empty() || max_items == 0 {
            return Ok(false);
        }
        let root = path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing data directory"))?;
        let folder = root.join("clips");
        fs::create_dir_all(&folder)?;
        let hash = Sha256::digest(bytes);
        let image_path = fs::canonicalize(folder)?.join(format!("wisland-{hash:x}.{extension}"));
        if !image_path.exists() {
            let temp =
                image_path.with_extension(format!("{}.{}.tmp", std::process::id(), next_id()));
            let mut file = fs::File::create_new(&temp)?;
            let result = file.write_all(bytes);
            drop(file);
            let result = result.and_then(|()| fs::rename(&temp, &image_path));
            if result.is_err() {
                let _ = fs::remove_file(&temp);
                result?;
            }
        }
        Ok(self.push_item("image", "", &image_path.to_string_lossy(), max_items))
    }

    fn push_item(&mut self, kind: &str, text: &str, image_path: &str, max_items: usize) -> bool {
        let existing = self.items.iter().position(|item| {
            item.kind == kind && item.text == text && item.image_path == image_path
        });
        let item = existing.map_or_else(
            || ClipboardItem {
                id: next_id(),
                kind: kind.into(),
                text: text.into(),
                image_path: image_path.into(),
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
        self.retain_items(|item| {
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
        self.retain_items(|item| item.id != id);
    }

    /// Removes all unpinned items, keeping pinned ones (matches `clipboard.py::clear`).
    pub fn clear_unpinned(&mut self) -> bool {
        let before = self.items.len();
        self.retain_items(|item| item.pinned);
        self.items.len() != before
    }

    pub fn items(&self) -> &[ClipboardItem] {
        &self.items
    }
}

impl ClipboardItem {
    pub fn copy_to_clipboard(&self, store: &Path) -> bool {
        if self.kind == "text" {
            return write_clipboard_text(&self.text);
        }
        let original = Path::new(&self.image_path);
        let copied = store
            .parent()
            .zip(original.file_name())
            .map(|(parent, name)| parent.join("clips").join(name));
        let file = copied
            .as_deref()
            .filter(|path| path.is_file())
            .unwrap_or(original);
        let Ok(file) = fs::File::open(file) else {
            return false;
        };
        const MAX_BYTES: u64 = 32 * 1024 * 1024;
        let mut bytes = Vec::new();
        use std::io::Read;
        if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
            || bytes.len() as u64 > MAX_BYTES
        {
            return false;
        }
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            let png = unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) };
            png != 0 && write_format(png, &bytes)
        } else if bytes.starts_with(b"BM") && bytes.len() > 54 {
            write_format(CF_DIB, &bytes[14..])
        } else {
            false
        }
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

pub fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub fn read_clipboard_text() -> Option<String> {
    let _clipboard = OpenClipboardGuard::open(HWND::default())?;
    if clipboard_excluded() {
        return None;
    }
    read_open_clipboard_text()
}

pub fn read_clipboard_files() -> Vec<std::path::PathBuf> {
    let Some(_clipboard) = OpenClipboardGuard::open(HWND::default()) else {
        return Vec::new();
    };
    if clipboard_excluded() {
        return Vec::new();
    }
    let Ok(handle) = (unsafe { GetClipboardData(CF_HDROP) }) else {
        return Vec::new();
    };
    crate::window::dropped_paths(HDROP(handle.0))
}

pub fn read_clipboard_image(max_bytes: u64) -> Option<(&'static str, Vec<u8>)> {
    let _clipboard = OpenClipboardGuard::open(HWND::default())?;
    if clipboard_excluded() {
        return None;
    }
    read_open_clipboard_image(max_bytes)
}

pub enum HistoryContent {
    Image(&'static str, Vec<u8>),
    Text(String),
    Skip,
}

/// Read formats and the sequence under one lock. None means the writer
/// still holds the clipboard; do not acknowledge the update in that case.
pub fn read_history_item(max_bytes: u64) -> Option<(u32, HistoryContent)> {
    let _clipboard = OpenClipboardGuard::open(HWND::default())?;
    let content = if clipboard_excluded() {
        HistoryContent::Skip
    } else if let Some((ext, bytes)) = read_open_clipboard_image(max_bytes) {
        HistoryContent::Image(ext, bytes)
    } else {
        read_open_clipboard_text().map_or(HistoryContent::Skip, HistoryContent::Text)
    };
    Some((clipboard_sequence(), content))
}

fn read_open_clipboard_image(max_bytes: u64) -> Option<(&'static str, Vec<u8>)> {
    let png = unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) };
    if png != 0
        && let Some(bytes) = read_global_bytes(png, max_bytes)
        && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return Some(("png", bytes));
    }
    let dib = read_global_bytes(CF_DIB, max_bytes.saturating_sub(14))?;
    dib_to_bmp(dib).map(|bytes| ("bmp", bytes))
}

fn read_global_bytes(format: u32, limit: u64) -> Option<Vec<u8>> {
    let memory = HGLOBAL(unsafe { GetClipboardData(format) }.ok()?.0);
    let len = unsafe { GlobalSize(memory) };
    if len == 0 || len as u64 > limit || len > isize::MAX as usize {
        return None;
    }
    let ptr = unsafe { GlobalLock(memory) }.cast::<u8>();
    if ptr.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
    let _ = unsafe { GlobalUnlock(memory) };
    Some(bytes)
}

fn dib_to_bmp(dib: Vec<u8>) -> Option<Vec<u8>> {
    let read_u32 = |offset| {
        dib.get(offset..offset + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let header = read_u32(0)?;
    if !matches!(header, 40 | 52 | 56 | 108 | 124) {
        return None;
    }
    let bits = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?);
    let masks = match (header, read_u32(16)?) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let colors = match read_u32(32)? {
        0 if (1..=8).contains(&bits) => 1_u32 << bits,
        count => count,
    };
    let offset = header
        .checked_add(masks)?
        .checked_add(colors.checked_mul(4)?)?;
    let dib_len = u32::try_from(dib.len()).ok()?;
    if offset >= dib_len {
        return None;
    }
    let len = dib_len.checked_add(14)?;
    let pixel_offset = offset.checked_add(14)?;
    let mut bmp = Vec::with_capacity(len as usize);
    bmp.extend(b"BM");
    bmp.extend(len.to_le_bytes());
    bmp.extend([0; 4]);
    bmp.extend(pixel_offset.to_le_bytes());
    bmp.extend(dib);
    Some(bmp)
}

fn clipboard_excluded() -> bool {
    unsafe {
        use windows::core::w;
        for name in [
            w!("ExcludeClipboardContentFromMonitorProcessing"),
            w!("Clipboard Viewer Ignore"),
        ] {
            let format = RegisterClipboardFormatW(name);
            if format != 0 && IsClipboardFormatAvailable(format).is_ok() {
                return true;
            }
        }
        let format = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        let Ok(handle) = GetClipboardData(format) else {
            return false;
        };
        let memory = HGLOBAL(handle.0);
        if GlobalSize(memory) < size_of::<u32>() {
            return false;
        }
        let ptr = GlobalLock(memory).cast::<u32>();
        if ptr.is_null() {
            return false;
        }
        let excluded = ptr.read_unaligned() == 0;
        let _ = GlobalUnlock(memory);
        excluded
    }
}

fn read_open_clipboard_text() -> Option<String> {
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
    let bytes =
        unsafe { std::slice::from_raw_parts(units.as_ptr().cast(), size_of_val(units.as_slice())) };
    write_format(CF_UNICODETEXT, bytes)
}

fn write_format(format: u32, data: &[u8]) -> bool {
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
    let Ok(memory) = (unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) }) else {
        return false;
    };
    let ptr = unsafe { GlobalLock(memory) }.cast::<u8>();
    if !ptr.is_null() {
        unsafe { ptr.copy_from_nonoverlapping(data.as_ptr(), data.len()) };
        let _ = unsafe { GlobalUnlock(memory) };
        if unsafe { EmptyClipboard().and_then(|()| SetClipboardData(format, HANDLE(memory.0))) }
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
        let mut store = ClipboardStore::load(&path)?;
        assert_eq!(store.items().len(), 2);
        assert_ne!(store.items()[0].id, store.items()[1].id);
        store.save(&path)?;
        let persisted = fs::read(&path);
        fs::remove_file(&path)?;
        assert_eq!(serde_json::from_slice::<Value>(&persisted?)?, input);
        Ok(())
    }

    #[test]
    fn image_cleanup_waits_for_commit_and_preserves_pins_and_unrelated_files() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "wisland-clips-{}-{}",
            std::process::id(),
            next_id()
        ));
        fs::create_dir(&root)?;
        let index = root.join("index.json");
        let mut store = ClipboardStore::default();
        store.push_image(&index, "png", &[1], 2)?;
        store.toggle_pin(&store.items()[0].id.clone());
        let user = root.join("clips/user.png");
        fs::write(&user, [0])?;
        for n in 2..=4 {
            store.push_image(&index, "png", &[n], 2)?;
        }
        store.remove(&store.items()[0].id.clone());
        store.clear_unpinned();
        assert!(store.save(&root).is_err());
        assert_eq!(fs::read_dir(root.join("clips"))?.count(), 5);
        store.save(&index)?;
        assert_eq!(fs::read_dir(root.join("clips"))?.count(), 2);
        assert!(user.exists() && Path::new(&store.items()[0].image_path).exists());
        fs::remove_dir_all(root)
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

    #[test]
    fn bitmap_format_keeps_header_and_pixel_offset() {
        let mut dib = vec![0; 44];
        dib[..4].copy_from_slice(&40_u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1_u32.to_le_bytes());
        dib[8..12].copy_from_slice(&1_u32.to_le_bytes());
        dib[12..14].copy_from_slice(&1_u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24_u16.to_le_bytes());
        let bmp = dib_to_bmp(dib.clone()).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(&bmp[10..14], &54_u32.to_le_bytes());
        assert_eq!(&bmp[14..], dib);
        assert!(dib_to_bmp(vec![0; 40]).is_none());
    }
}
