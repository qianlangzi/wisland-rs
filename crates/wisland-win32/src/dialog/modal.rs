use super::compute_center_pos;
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, IsWindowEnabled, SetFocus, VK_ESCAPE, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

pub(crate) const EM_SETSEL: u32 = 0x00B1;

pub(crate) fn owner_scale(owner: HWND) -> f32 {
    let dpi = if owner.is_invalid() {
        96
    } else {
        unsafe { GetDpiForWindow(owner) }
    };
    (dpi as f32 / 96.0).clamp(1.0, 2.5)
}

pub(crate) fn register_class(name: PCWSTR, proc: WNDPROC) {
    unsafe {
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: proc,
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    }
}

/// Destroy the popup before the backing state and its GDI objects go out of scope.
pub(crate) struct ModalWindow {
    pub hwnd: HWND,
    disabled_owner: Option<HWND>,
    deadline: Option<Instant>,
}

impl ModalWindow {
    /// Safety: class and title must be valid strings for CreateWindowExW. The
    /// class procedure must expect this pointer, kept alive until the guard drops.
    pub unsafe fn create(
        owner: HWND,
        class: PCWSTR,
        title: PCWSTR,
        size: (i32, i32),
        state: *const std::ffi::c_void,
        deadline: Option<Instant>,
    ) -> Option<Self> {
        let (width, height) = size;
        let (x, y) = compute_center_pos(owner, width, height);
        let style = if owner.is_invalid() {
            WS_EX_APPWINDOW
        } else {
            WS_EX_TOOLWINDOW
        };
        unsafe {
            let hwnd = CreateWindowExW(
                style,
                class,
                title,
                WS_POPUP | WS_CLIPCHILDREN,
                x,
                y,
                width,
                height,
                owner,
                None,
                GetModuleHandleW(None).ok()?,
                Some(state),
            )
            .ok()?;
            let mut window = Self {
                hwnd,
                disabled_owner: None,
                deadline,
            };
            // The owner loop is suspended. A timer wakes GetMessageW even while idle.
            if let Some(end) = deadline {
                let remaining = end.saturating_duration_since(Instant::now());
                if remaining.is_zero()
                    || SetTimer(hwnd, 1, remaining.as_millis().clamp(1, 30_000) as u32, None) == 0
                {
                    return None;
                }
            }
            if !owner.is_invalid() && IsWindowEnabled(owner).as_bool() {
                window.disabled_owner = Some(owner);
                let _ = EnableWindow(owner, false);
            }
            Some(window)
        }
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// Do not borrow the dialog state while pumping reentrant native messages.
    pub fn next(&self, tab_navigation: bool) -> Option<MSG> {
        let mut msg = MSG::default();
        unsafe {
            loop {
                let ret = GetMessageW(&mut msg, None, 0, 0).0;
                if ret == 0 {
                    PostQuitMessage(msg.wParam.0 as i32);
                }
                if ret <= 0 || self.deadline.is_some_and(|end| Instant::now() >= end) {
                    return None;
                }
                if msg.message == WM_KEYDOWN {
                    let vk = msg.wParam.0 as u16;
                    if vk == VK_ESCAPE.0 {
                        return None;
                    }
                    if tab_navigation && vk == VK_TAB.0 {
                        let reverse = GetKeyState(i32::from(VK_SHIFT.0)) < 0;
                        if let Ok(next) = GetNextDlgTabItem(self.hwnd, msg.hwnd, reverse) {
                            let _ = SetFocus(next);
                            SendMessageW(next, EM_SETSEL, WPARAM(0), LPARAM(-1));
                        }
                        continue;
                    }
                }
                return Some(msg);
            }
        }
    }
}

impl Drop for ModalWindow {
    fn drop(&mut self) {
        unsafe {
            if let Some(owner) = self.disabled_owner {
                let _ = EnableWindow(owner, true);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
