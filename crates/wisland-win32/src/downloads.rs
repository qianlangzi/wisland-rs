//! Zero-plugin Windows Downloads folder watcher.
//!
//! Uses `FindFirstChangeNotificationW` so the background thread sleeps at 0% CPU
//! in the kernel whenever no download is active, and only samples file growth
//! at ~800ms intervals while a browser/downloader temp file is actively writing.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
            FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
        },
        System::{
            Com::CoTaskMemFree,
            Threading::{
                CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
            },
        },
        UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    },
    core::PCWSTR,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveDownload {
    pub display_name: String,
    pub downloaded_bytes: u64,
    pub speed_bps: u64,
    pub active_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedDownload {
    pub filename: String,
    pub size_bytes: u64,
    pub folder: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadSnapshot {
    pub folder: PathBuf,
    pub active: Option<ActiveDownload>,
    pub completed: Option<CompletedDownload>,
}

pub fn downloads_folder() -> Option<PathBuf> {
    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.as_ptr().cast()));
            if let Some(path) = s.filter(|p| !p.is_empty()) {
                return Some(PathBuf::from(path));
            }
        }
    }
    std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Downloads"))
}

/// Known browser / downloader temporary suffixes.
pub fn strip_download_temp_suffix(name: &str) -> Option<(&str, bool)> {
    let lower = name.to_ascii_lowercase();
    for suffix in [".crdownload", ".part", ".aria2", ".fdmdownload", ".td"] {
        if lower.ends_with(suffix) && name.len() > suffix.len() {
            return Some((&name[..name.len() - suffix.len()], false));
        }
    }
    if lower.ends_with(".tmp") && name.len() > 4 {
        return Some((&name[..name.len() - 4], true));
    }
    None
}

struct TrackedTemp {
    display_name: String,
    is_generic_tmp: bool,
    bytes: u64,
    speed_bps: u64,
    last_growth: Instant,
    last_sample: Instant,
    confirmed: bool,
}

pub struct DownloadWatcher {
    stop_event: usize,
    rx: mpsc::Receiver<DownloadSnapshot>,
    folder: PathBuf,
    join: Option<std::thread::JoinHandle<()>>,
}

impl DownloadWatcher {
    pub fn start() -> Option<Self> {
        let folder = downloads_folder()?;
        if !folder.is_dir() {
            return None;
        }
        let stop_handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()).ok()? };
        let stop_raw = stop_handle.0 as usize;
        let (tx, rx) = mpsc::channel();
        let watch_dir = folder.clone();
        let join = std::thread::Builder::new()
            .name("wisland-downloads".into())
            .spawn(move || run_watcher(watch_dir, HANDLE(stop_raw as *mut _), tx))
            .ok()?;
        Some(Self {
            stop_event: stop_raw,
            rx,
            folder,
            join: Some(join),
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Drain pending snapshots, preserving any completion event from the batch.
    pub fn drain_latest(&self) -> Option<DownloadSnapshot> {
        let mut latest: Option<DownloadSnapshot> = None;
        let mut completed: Option<CompletedDownload> = None;
        while let Ok(snap) = self.rx.try_recv() {
            if snap.completed.is_some() {
                completed = snap.completed.clone();
            }
            latest = Some(snap);
        }
        if let Some(mut snap) = latest {
            if snap.completed.is_none() {
                snap.completed = completed;
            }
            Some(snap)
        } else {
            None
        }
    }
}

impl Drop for DownloadWatcher {
    fn drop(&mut self) {
        let h = HANDLE(self.stop_event as *mut _);
        unsafe {
            let _ = SetEvent(h);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        unsafe {
            let _ = CloseHandle(h);
        }
    }
}

fn wide_null(p: &Path) -> Vec<u16> {
    OsStr::new(p)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn run_watcher(folder: PathBuf, stop_event: HANDLE, tx: mpsc::Sender<DownloadSnapshot>) {
    let wide = wide_null(&folder);
    let filter =
        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
    let Ok(change_handle) =
        (unsafe { FindFirstChangeNotificationW(PCWSTR(wide.as_ptr()), false, filter) })
    else {
        return;
    };

    let mut tracked: HashMap<String, TrackedTemp> = HashMap::new();
    let mut known_files: HashSet<String> = snapshot_normal_files(&folder);
    let mut last_sent_active: Option<ActiveDownload> = None;

    loop {
        if tracked.is_empty() {
            // Zero-CPU kernel sleep until Downloads actually changes or app exits.
            let handles = [stop_event, change_handle];
            let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            if wait == WAIT_OBJECT_0 {
                break;
            }
            // Small debounce so the browser creates and opens the temp file.
            if unsafe { WaitForSingleObject(stop_event, 150) } == WAIT_OBJECT_0 {
                break;
            }
            let _ = unsafe { FindNextChangeNotification(change_handle) };
        } else {
            if unsafe { WaitForSingleObject(stop_event, 800) } == WAIT_OBJECT_0 {
                break;
            }
            let _ = unsafe { FindNextChangeNotification(change_handle) };
        }

        let now = Instant::now();
        let completed = scan_downloads(&folder, now, &mut tracked, &mut known_files);
        let active = pick_primary_active(&tracked);

        if completed.is_some() || active != last_sent_active {
            last_sent_active = active.clone();
            if tx
                .send(DownloadSnapshot {
                    folder: folder.clone(),
                    active,
                    completed,
                })
                .is_err()
            {
                break;
            }
        }
    }

    let _ = unsafe { FindCloseChangeNotification(change_handle) };
}

fn snapshot_normal_files(folder: &Path) -> HashSet<String> {
    let mut set = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if strip_download_temp_suffix(&name).is_none() {
                set.insert(name);
            }
        }
    }
    set
}

fn scan_downloads(
    folder: &Path,
    now: Instant,
    tracked: &mut HashMap<String, TrackedTemp>,
    known_files: &mut HashSet<String>,
) -> Option<CompletedDownload> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return None;
    };

    let mut seen_temps = HashSet::new();
    let mut current_normals: Vec<(String, u64, Option<SystemTime>)> = Vec::new();

    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let len = meta.len();

        if let Some((stripped, is_tmp)) = strip_download_temp_suffix(&name) {
            seen_temps.insert(name.clone());
            match tracked.get_mut(&name) {
                Some(item) => {
                    let dt = now
                        .saturating_duration_since(item.last_sample)
                        .as_secs_f64();
                    if len > item.bytes && dt >= 0.1 {
                        let inst_speed = ((len - item.bytes) as f64 / dt).round() as u64;
                        item.speed_bps = if item.speed_bps == 0 {
                            inst_speed
                        } else {
                            (item.speed_bps * 3 + inst_speed * 2) / 5
                        };
                        item.bytes = len;
                        item.last_growth = now;
                        item.confirmed = true;
                    } else if now.saturating_duration_since(item.last_growth)
                        > Duration::from_secs(2)
                    {
                        item.speed_bps = 0;
                    }
                    item.last_sample = now;
                }
                None => {
                    // Confirm browser-specific temp files immediately; generic `.tmp`
                    // files require >=256KB or observed byte growth to avoid noise.
                    let confirmed = !is_tmp || len >= 256 * 1024;
                    tracked.insert(
                        name.clone(),
                        TrackedTemp {
                            display_name: stripped.to_string(),
                            is_generic_tmp: is_tmp,
                            bytes: len,
                            speed_bps: 0,
                            last_growth: now,
                            last_sample: now,
                            confirmed,
                        },
                    );
                }
            }
        } else {
            current_normals.push((name, len, meta.modified().ok()));
        }
    }

    // Detect finished downloads (tracked temp file vanished).
    let vanished_keys: Vec<String> = tracked
        .keys()
        .filter(|k| !seen_temps.contains(*k))
        .cloned()
        .collect();
    let mut vanished = Vec::with_capacity(vanished_keys.len());
    for key in vanished_keys {
        if let Some(item) = tracked.remove(&key) {
            vanished.push((key, item));
        }
    }

    // Also prune stale unconfirmed `.tmp` entries that never grew for >6s.
    tracked.retain(|_, v| {
        !(v.is_generic_tmp
            && !v.confirmed
            && now.saturating_duration_since(v.last_growth) > Duration::from_secs(6))
    });

    let mut completed = None;
    let sys_now = SystemTime::now();
    for (_temp_name, item) in vanished {
        if !item.confirmed {
            continue;
        }
        // 1. Direct match: stripped filename now exists in Downloads.
        if let Some((fname, size, _)) = current_normals
            .iter()
            .find(|(n, sz, _)| *n == item.display_name && *sz > 0)
        {
            completed = Some(CompletedDownload {
                filename: fname.clone(),
                size_bytes: *size,
                folder: folder.to_path_buf(),
            });
            continue;
        }
        // 2. Fallback for Chrome's `Unconfirmed 12345.crdownload` -> final renamed file.
        if let Some((fname, size, _)) = current_normals.iter().find(|(n, sz, mtime)| {
            *sz > 0
                && !known_files.contains(n)
                && mtime
                    .and_then(|t| sys_now.duration_since(t).ok())
                    .map(|age| age <= Duration::from_secs(8))
                    .unwrap_or(false)
        }) {
            completed = Some(CompletedDownload {
                filename: fname.clone(),
                size_bytes: *size,
                folder: folder.to_path_buf(),
            });
        }
    }

    known_files.clear();
    for (name, _, _) in current_normals {
        known_files.insert(name);
    }

    completed
}

fn pick_primary_active(tracked: &HashMap<String, TrackedTemp>) -> Option<ActiveDownload> {
    let confirmed: Vec<&TrackedTemp> = tracked.values().filter(|t| t.confirmed).collect();
    if confirmed.is_empty() {
        return None;
    }
    let best = confirmed
        .iter()
        .max_by_key(|t| (t.speed_bps, t.bytes))
        .copied()?;
    Some(ActiveDownload {
        display_name: clean_unconfirmed_name(&best.display_name),
        downloaded_bytes: best.bytes,
        speed_bps: best.speed_bps,
        active_count: confirmed.len(),
    })
}

fn clean_unconfirmed_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.starts_with("Unconfirmed ") || trimmed.starts_with("未确认 ") {
        "正在下载文件".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_download_temp_suffixes() {
        assert_eq!(
            strip_download_temp_suffix("video.mp4.crdownload"),
            Some(("video.mp4", false))
        );
        assert_eq!(
            strip_download_temp_suffix("archive.zip.part"),
            Some(("archive.zip", false))
        );
        assert_eq!(
            strip_download_temp_suffix("setup.exe.tmp"),
            Some(("setup.exe", true))
        );
        assert_eq!(strip_download_temp_suffix("readme.txt"), None);
    }

    #[test]
    fn cleans_chrome_unconfirmed_placeholder_name() {
        assert_eq!(clean_unconfirmed_name("Unconfirmed 481920"), "正在下载文件");
        assert_eq!(clean_unconfirmed_name("rustup-init.exe"), "rustup-init.exe");
    }
}
