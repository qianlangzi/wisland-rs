pub mod audio;
pub mod autostart;
pub mod capture;
pub mod clash_client;
pub mod clash_launch;
pub mod clipboard;
pub mod dcomp;
mod dialog;
pub mod downloads;
mod duration_dialog;
mod file_picker;
pub mod hotkey;
mod kugou;
mod material;
pub mod media;
pub mod monitor;
pub mod notify;
pub mod private_data;
mod strategy_dialog;
pub mod system;
mod text_dialog;
pub mod tray;
pub mod window;

pub use audio::{AudioEndpoint, AudioStatus};
pub use autostart::{is_autostart_enabled, set_autostart_enabled};
pub use capture::{
    CapturedBackdrop, capture_screen_region, capture_screen_region_for_window,
    compute_luminance_and_sig,
};
pub use clash_client::{
    ClashClient, ClashSnapshot, read_clash_subscription, read_sysproxy, write_sysproxy,
};
pub use clash_launch::{
    ClashEndpoint, ClashMode, LauncherEntry, discover_clash_endpoint, expand_env_vars, launch_app,
    parse_clash_controller_yaml, parse_clash_mode_json,
};
pub use clipboard::{
    ClipboardItem, ClipboardStore, clipboard_sequence, is_excluded_format_name,
    read_clipboard_files, read_clipboard_image, read_clipboard_text, send_ctrl_v,
    write_clipboard_text,
};
pub use dcomp::DirectCompositionHost;
pub use downloads::{
    ActiveDownload, CompletedDownload, DownloadSnapshot, DownloadWatcher, downloads_folder,
};
pub use duration_dialog::prompt_duration;
pub use file_picker::{pick_folder, pick_open_file, pick_open_files};
pub use hotkey::{HotkeyManager, parse_hotkey};
pub use media::{MediaController, MediaState, select_session_index};
pub use monitor::{
    SystemMonitorSampler, SystemMonitorSnapshot, format_bytes_short, format_speed_compact,
};
pub use notify::{
    NotificationItem, ToastApp, WpnDbPoller, cursor_in_system_tray, exe_name_of_hwnd,
    extract_toast_texts, foreground_exe_name, is_shell_flash_candidate, open_or_focus_app,
    parse_toast_xml, scan_notify_popups,
};
pub use strategy_dialog::{StrategyEntry, prompt_strategy_form};
pub use system::{
    ForegroundWindowState, PowerStatus, RadioState, caps_lock_on, foreign_topmost_blockers,
    nearest_free_center, query_brightness, query_foreground_state, query_power_status,
    query_radios, set_bluetooth_enabled, set_brightness, set_wifi_enabled, wait_for_process_exit,
};
pub use text_dialog::{
    confirm_choice, prompt_fields, prompt_list, prompt_secret, prompt_text, view_text,
    view_text_until,
};
pub use tray::{TrayIcon, TrayMenuItem};
pub use window::{
    IslandInstance, IslandWindow, MouseButton, WinEvent, attach_parent_console,
    enable_per_monitor_dpi, process_working_set_mb,
};

static POPUP_THEME_DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_popup_theme_dark(dark: bool) {
    POPUP_THEME_DARK.store(dark, std::sync::atomic::Ordering::Relaxed);
}

pub fn popup_theme_dark() -> bool {
    POPUP_THEME_DARK.load(std::sync::atomic::Ordering::Relaxed)
}

fn ensure_winrt_mta() {
    use std::sync::{OnceLock, mpsc};
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

    static MTA_KEEPER: OnceLock<()> = OnceLock::new();
    MTA_KEEPER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<()>();
        let _ = std::thread::Builder::new()
            .name("wisland-winrt-mta".into())
            .spawn(move || {
                // Keep one MTA reference alive for the process lifetime so `windows`
                // global WinRT `FactoryCache` pointers never dangle after RoUninitialize.
                let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
                let _ = tx.send(());
                loop {
                    std::thread::park();
                }
            });
        let _ = rx.recv();
    });
}

fn on_winrt<T: Send>(work: impl FnOnce() -> T + Send) -> Option<T> {
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

    ensure_winrt_mta();

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }

    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
                let _apartment = Apartment;
                Some(work())
            })
            .ok()?
            .join()
            .ok()?
    })
}

#[derive(Debug, thiserror::Error)]
pub enum Win32Error {
    #[error("{0}")]
    Windows(#[from] windows::core::Error),
    #[error("window dimensions must be positive, finite, and fit in physical pixels")]
    InvalidWindowSize,
    #[error("failed to apply the island input region")]
    InputRegion,
    #[error("a tray icon is already attached to this window")]
    TrayIconAlreadyAttached,
    #[error("Shell_NotifyIconW could not add the tray icon")]
    TrayIconAddFailed,
}

// These tests create top-level windows in the same executable. Keep the activation
// fixture from selecting another test's dialog during process-wide enumeration.
#[cfg(test)]
pub(crate) static NATIVE_WINDOW_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
