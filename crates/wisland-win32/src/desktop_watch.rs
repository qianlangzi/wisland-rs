use super::{Cell, HWND, IslandWindow, RECT};
use windows::Win32::{
    System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener},
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        WindowsAndMessaging::{
            EVENT_SYSTEM_FOREGROUND, GWL_STYLE, GetWindowLongPtrW, GetWindowRect,
            WINEVENT_OUTOFCONTEXT,
        },
    },
};

// Out-of-context callbacks run on the registering message-pump thread.
// No borrowed window state or application pointer crosses the ABI boundary.
thread_local! {
    static FOCUS_GENERATION: Cell<u64> = const { Cell::new(0) };
}

unsafe extern "system" fn focus_changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    FOCUS_GENERATION.set(FOCUS_GENERATION.get().wrapping_add(1));
}

/// Only the main island subscribes. Settings and notification windows share
/// its message pump, but never own the desktop subscriptions.
pub struct DesktopWatch<'a> {
    window: &'a IslandWindow,
    clipboard: bool,
    hook: HWINEVENTHOOK,
    generation: u64,
    geometry: Option<(isize, RECT, isize)>,
}

impl<'a> DesktopWatch<'a> {
    pub fn new(window: &'a IslandWindow) -> Self {
        let generation = FOCUS_GENERATION.get();
        let hwnd = window.state.hwnd.get();
        let clipboard = unsafe { AddClipboardFormatListener(hwnd) }.is_ok();
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(focus_changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        Self {
            window,
            clipboard,
            hook,
            generation,
            geometry: None,
        }
    }

    pub fn watches_clipboard(&self) -> bool {
        self.clipboard
    }

    pub fn take_clipboard_change(&self) -> bool {
        self.window.state.clipboard_changed.replace(false)
    }

    pub fn watches_focus(&self) -> bool {
        !self.hook.is_invalid()
    }

    pub fn take_focus_change(&mut self) -> bool {
        let generation = FOCUS_GENERATION.get();
        let changed = generation != self.generation;
        self.generation = generation;
        changed
    }

    // F11 or maximizing in place need not switch foreground HWND. Keep the
    // original 250 ms check for these, without a global location-change hook.
    pub fn geometry_changed(&mut self, foreground: isize) -> bool {
        let hwnd = HWND(foreground as _);
        let mut rect = RECT::default();
        if hwnd.is_invalid() || unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            self.geometry = None;
            return true;
        }
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) };
        let key = (foreground, rect, style);
        self.geometry.replace(key) != Some(key)
    }
}

impl Drop for DesktopWatch<'_> {
    fn drop(&mut self) {
        unsafe {
            if self.watches_focus() {
                let _ = UnhookWinEvent(self.hook);
            }
            if self.clipboard {
                let _ = RemoveClipboardFormatListener(self.window.state.hwnd.get());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::{SendMessageW, WM_CLIPBOARDUPDATE},
    };

    #[test]
    fn notifications_coalesce_and_watch_can_be_reinstalled() {
        let window = IslandWindow::new(120., 40., "desktop watch").unwrap();
        for _ in 0..2 {
            let mut watch = DesktopWatch::new(&window);
            assert!(watch.watches_clipboard());
            assert!(watch.watches_focus());
            assert!(watch.geometry_changed(window.hwnd()));
            assert!(!watch.geometry_changed(window.hwnd()));
            for _ in 0..2 {
                unsafe {
                    SendMessageW(
                        window.state.hwnd.get(),
                        WM_CLIPBOARDUPDATE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                    focus_changed(
                        watch.hook,
                        EVENT_SYSTEM_FOREGROUND,
                        HWND::default(),
                        0,
                        0,
                        0,
                        0,
                    );
                }
            }
            assert!(watch.take_clipboard_change());
            assert!(!watch.take_clipboard_change());
            assert!(watch.take_focus_change());
            assert!(!watch.take_focus_change());
        }
    }
}
