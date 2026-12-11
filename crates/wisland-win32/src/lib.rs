pub mod capture;
pub mod dcomp;
pub mod hotkey;
pub mod tray;
pub mod window;

pub use capture::{CapturedBackdrop, capture_screen_region, compute_luminance_and_sig};
pub use dcomp::DirectCompositionHost;
pub use hotkey::{HotkeyManager, parse_hotkey};
pub use tray::{TrayIcon, TrayMenuItem};
pub use window::{HitTestFn, IslandWindow, MouseButton, WinEvent, process_working_set_mb};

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
