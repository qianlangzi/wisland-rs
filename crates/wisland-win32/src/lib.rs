pub mod audio;
pub mod capture;
pub mod clash_launch;
pub mod clipboard;
pub mod dcomp;
pub mod hotkey;
pub mod media;
pub mod notify;
pub mod system;
mod text_dialog;
pub mod tray;
pub mod window;

pub use audio::{AudioEndpoint, AudioStatus};
pub use capture::{CapturedBackdrop, capture_screen_region, compute_luminance_and_sig};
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
pub use hotkey::{HotkeyManager, parse_hotkey};
pub use media::{MediaController, MediaState, select_session_index};
pub use notify::{NotificationItem, ToastApp, WpnDbPoller, extract_toast_texts, parse_toast_xml};
pub use system::{
    ForegroundWindowState, RadioState, foreign_topmost_blockers, nearest_free_center,
    query_foreground_state, query_radios,
};
pub use text_dialog::{prompt_secret, prompt_text, view_text};
pub use tray::{TrayIcon, TrayMenuItem};
pub use window::{
    HitTestFn, IslandInstance, IslandWindow, MouseButton, WinEvent, attach_parent_console,
    enable_per_monitor_dpi, process_working_set_mb,
};

fn on_winrt<T: Send>(work: impl FnOnce() -> T + Send) -> Option<T> {
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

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
    #[error("a tray icon is already attached to this window")]
    TrayIconAlreadyAttached,
    #[error("Shell_NotifyIconW could not add the tray icon")]
    TrayIconAddFailed,
}
