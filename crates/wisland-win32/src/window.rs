use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, OnceLock},
};

use windows::{
    Win32::{
        Foundation::{
            ERROR_SUCCESS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
            SetLastError, WPARAM,
        },
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        System::{
            LibraryLoader::GetModuleHandleW,
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
                GetDpiForWindow, SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{
                ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
            },
            Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, PCWSTR, w},
};
use wisland_core::shape::{PointF, RectF};

use crate::{
    Win32Error,
    tray::{self, TrayMenuItem},
};

const WINDOW_CLASS: PCWSTR = w!("WislandRustIsland");
const WM_MOUSELEAVE: u32 = 0x02a3;
pub const WM_WISLAND_WAKE: u32 = 0x8042;
pub const WM_WISLAND_TRAY_COMMAND: u32 = WM_APP + 1;
pub type HitTestFn = Arc<dyn Fn(PointF) -> bool + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WinEvent {
    MouseMove {
        logical: PointF,
        screen: PointF,
    },
    MouseDown {
        button: MouseButton,
        logical: PointF,
        screen: PointF,
    },
    MouseUp {
        button: MouseButton,
        logical: PointF,
        screen: PointF,
    },
    MouseWheel {
        delta: f32,
    },
    MouseLeave,
    Hotkey {
        id: i32,
    },
    TrayCommand {
        id: u16,
    },
    FilesDropped(Vec<PathBuf>),
    Wake,
    DpiChanged {
        scale: f32,
    },
    Quit,
}

#[derive(Default)]
struct WindowState {
    hwnd: Cell<HWND>,
    scale: Cell<f32>,
    tracking: Cell<bool>,
    passthrough: Cell<bool>,
    hit_test: RefCell<Option<HitTestFn>>,
    events: RefCell<Vec<WinEvent>>,
    tray_menu: RefCell<Option<Rc<[TrayMenuItem]>>>,
}

pub struct IslandWindow {
    state: Rc<WindowState>,
}

impl IslandWindow {
    pub fn new(logical_w: f32, logical_h: f32, title: &str) -> Result<Self, Win32Error> {
        let _dpi = PhysicalDpiContext::enter();
        let scale = dpi_scale(unsafe { GetDpiForSystem() });
        let width = physical_extent(logical_w, scale)?;
        let height = physical_extent(logical_h, scale)?;
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
        register_class(instance)?;
        let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                WINDOW_CLASS,
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                width,
                height,
                None,
                None,
                instance,
                None,
            )?
        };
        let window = Self {
            state: Rc::new(WindowState::default()),
        };
        window.state.hwnd.set(hwnd);
        unsafe { DragAcceptFiles(hwnd, true) };
        let scale = dpi_scale(unsafe { GetDpiForWindow(hwnd) });
        window.state.scale.set(scale);
        let width = physical_extent(logical_w, scale)?;
        let height = physical_extent(logical_h, scale)?;
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
            )?;
            let raw = Rc::into_raw(window.state.clone());
            SetLastError(ERROR_SUCCESS);
            if SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) == 0
                && GetLastError() != ERROR_SUCCESS
            {
                let error = Error::from_win32();
                drop(Rc::from_raw(raw));
                return Err(error.into());
            }
        }
        Ok(window)
    }

    pub fn hwnd(&self) -> isize {
        self.state.hwnd.get().0 as isize
    }

    pub fn dpi_scale(&self) -> f32 {
        self.state.scale.get()
    }

    pub fn physical_size(&self) -> (u32, u32) {
        let _dpi = PhysicalDpiContext::enter();
        let mut rect = RECT::default();
        let _ = unsafe { GetClientRect(self.state.hwnd.get(), &mut rect) };
        (rect.right as u32, rect.bottom as u32)
    }

    pub fn set_position(&self, screen_x: i32, screen_y: i32) {
        let _dpi = PhysicalDpiContext::enter();
        let _ = unsafe {
            SetWindowPos(
                self.state.hwnd.get(),
                None,
                screen_x,
                screen_y,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
            )
        };
    }

    pub fn show(&self) {
        let _ = unsafe { ShowWindow(self.state.hwnd.get(), SW_SHOWNOACTIVATE) };
    }

    pub fn hide(&self) {
        let _ = unsafe { ShowWindow(self.state.hwnd.get(), SW_HIDE) };
    }

    pub fn set_hit_test(&self, cb: HitTestFn) {
        self.state.hit_test.replace(Some(cb));
    }

    pub fn set_keep_on_top(&self, on: bool) {
        let insert_after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = unsafe {
            SetWindowPos(
                self.state.hwnd.get(),
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE,
            )
        };
    }

    pub fn set_passthrough(&self, on: bool) {
        self.state.passthrough.set(on);
        let hwnd = self.state.hwnd.get();
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let bit = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                if on { style | bit } else { style & !bit },
            );
        }
    }

    pub fn set_exclude_from_capture(&self, on: bool) -> bool {
        let affinity = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
        unsafe { SetWindowDisplayAffinity(self.state.hwnd.get(), affinity) }.is_ok()
    }

    pub fn primary_monitor_work_rect() -> RectF {
        let _dpi = PhysicalDpiContext::enter();
        let mut rect = RECT::default();
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut rect as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
            )
        };
        let scale = dpi_scale(unsafe { GetDpiForSystem() });
        RectF {
            x: rect.left as f32 / scale,
            y: rect.top as f32 / scale,
            w: (rect.right - rect.left) as f32 / scale,
            h: (rect.bottom - rect.top) as f32 / scale,
        }
    }

    /// Drains the calling thread's message queue and returns this window's events.
    pub fn pump_events(&self) -> Vec<WinEvent> {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    self.state.events.borrow_mut().push(WinEvent::Quit);
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        self.state.events.take()
    }

    pub fn show_context_menu(&self) {
        let menu = self.state.tray_menu.borrow().clone();
        if let Some(menu) = menu {
            tray::show_menu(self.state.hwnd.get(), &menu);
        }
    }

    pub fn set_mouse_capture(&self) {
        unsafe {
            SetCapture(self.state.hwnd.get());
        }
    }

    pub fn release_mouse_capture(&self) {
        unsafe {
            let _ = ReleaseCapture();
        }
    }

    pub(crate) fn attach_tray_menu(&self, items: Rc<[TrayMenuItem]>) -> Result<(), Win32Error> {
        let mut menu = self.state.tray_menu.borrow_mut();
        if menu.is_some() {
            return Err(Win32Error::TrayIconAlreadyAttached);
        }
        *menu = Some(items);
        Ok(())
    }

    pub(crate) fn detach_tray_menu(&self) {
        self.state.tray_menu.take();
    }
}

impl Drop for IslandWindow {
    fn drop(&mut self) {
        let hwnd = self.state.hwnd.get();
        if !hwnd.is_invalid() {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }
}

fn register_class(instance: HINSTANCE) -> Result<(), Error> {
    static REGISTERED: OnceLock<Result<(), Error>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| unsafe {
            let class = WNDCLASSW {
                hInstance: instance,
                lpszClassName: WINDOW_CLASS,
                lpfnWndProc: Some(window_proc),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                Err(Error::from_win32())
            } else {
                Ok(())
            }
        })
        .clone()
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowState;
    if raw.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe {
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let state = Rc::from_raw(raw);
            state.hwnd.set(HWND::default());
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        Rc::increment_strong_count(raw);
        Rc::from_raw(raw)
    };
    let event = match msg {
        WM_NCHITTEST => {
            let mut client = message_point(lparam);
            let cb = state.hit_test.borrow().clone();
            let hit = !state.passthrough.get()
                && unsafe { ScreenToClient(hwnd, &mut client) }.as_bool()
                && cb.is_none_or(|cb| {
                    catch_unwind(AssertUnwindSafe(|| {
                        cb(physical_to_logical(client.x, client.y, state.scale.get()))
                    }))
                    .unwrap_or(false)
                });
            return LRESULT((if hit { HTCLIENT as i32 } else { HTTRANSPARENT }) as isize);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_MBUTTONDOWN | WM_MBUTTONUP => {
            let client = message_point(lparam);
            let mut screen = client;
            if !unsafe { ClientToScreen(hwnd, &mut screen) }.as_bool() {
                return LRESULT(0);
            }
            let logical = physical_to_logical(client.x, client.y, state.scale.get());
            let screen = PointF::new(screen.x as f32, screen.y as f32);
            match msg {
                WM_MOUSEMOVE => {
                    if !state.tracking.get() {
                        let mut tracking = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        state
                            .tracking
                            .set(unsafe { TrackMouseEvent(&mut tracking) }.is_ok());
                    }
                    WinEvent::MouseMove { logical, screen }
                }
                WM_LBUTTONDOWN => WinEvent::MouseDown {
                    button: MouseButton::Left,
                    logical,
                    screen,
                },
                WM_LBUTTONUP => WinEvent::MouseUp {
                    button: MouseButton::Left,
                    logical,
                    screen,
                },
                WM_RBUTTONDOWN => WinEvent::MouseDown {
                    button: MouseButton::Right,
                    logical,
                    screen,
                },
                WM_RBUTTONUP => WinEvent::MouseUp {
                    button: MouseButton::Right,
                    logical,
                    screen,
                },
                WM_MBUTTONDOWN => WinEvent::MouseDown {
                    button: MouseButton::Middle,
                    logical,
                    screen,
                },
                _ => WinEvent::MouseUp {
                    button: MouseButton::Middle,
                    logical,
                    screen,
                },
            }
        }
        WM_MOUSELEAVE => {
            state.tracking.set(false);
            WinEvent::MouseLeave
        }
        WM_MOUSEWHEEL => WinEvent::MouseWheel {
            delta: (wparam.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32,
        },
        WM_HOTKEY => WinEvent::Hotkey {
            id: wparam.0 as i32,
        },
        WM_WISLAND_WAKE => WinEvent::Wake,
        WM_WISLAND_TRAY_COMMAND => WinEvent::TrayCommand {
            id: wparam.0 as u16,
        },
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = unsafe { DragQueryFileW(hdrop, i, None) } as usize;
                if len > 0 {
                    let mut buf = vec![0u16; len + 1];
                    let copied = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) } as usize;
                    if copied > 0 {
                        paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..copied])));
                    }
                }
            }
            unsafe { DragFinish(hdrop) };
            WinEvent::FilesDropped(paths)
        }
        tray::WM_TRAY_ICON => {
            if lparam.0 as u32 == WM_RBUTTONUP && wparam.0 == tray::TRAY_ICON_ID as usize {
                let menu = state.tray_menu.borrow().clone();
                if let Some(menu) = menu {
                    tray::show_menu(hwnd, &menu);
                }
            }
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let scale = dpi_scale(wparam.0 as u16 as u32);
            state.scale.set(scale);
            if lparam.0 != 0 {
                let rect = unsafe { *(lparam.0 as *const RECT) };
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                };
            }
            WinEvent::DpiChanged { scale }
        }
        WM_CLOSE => WinEvent::Quit,
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    };
    state.events.borrow_mut().push(event);
    LRESULT(0)
}

fn message_point(lparam: LPARAM) -> POINT {
    POINT {
        x: lparam.0 as i16 as i32,
        y: (lparam.0 >> 16) as i16 as i32,
    }
}

fn dpi_scale(dpi: u32) -> f32 {
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

fn physical_extent(logical: f32, scale: f32) -> Result<i32, Win32Error> {
    let physical = (f64::from(logical) * f64::from(scale)).round();
    if logical > 0.0 && physical <= f64::from(i32::MAX) {
        Ok(physical.max(1.0) as i32)
    } else {
        Err(Win32Error::InvalidWindowSize)
    }
}

pub fn physical_to_logical(x: i32, y: i32, scale: f32) -> PointF {
    PointF::new(x as f32 / scale, y as f32 / scale)
}

pub(crate) struct PhysicalDpiContext(DPI_AWARENESS_CONTEXT);

impl PhysicalDpiContext {
    pub(crate) fn enter() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for PhysicalDpiContext {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

pub fn process_working_set_mb() -> f64 {
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) }.is_ok() {
        counters.WorkingSetSize as f64 / (1024.0 * 1024.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_process_working_set() {
        assert!(process_working_set_mb() > 0.0);
    }

    #[test]
    fn converts_physical_to_logical_at_each_scale() {
        for (scale, x, y) in [
            (1.0, 40, -20),
            (1.25, 50, -25),
            (1.5, 60, -30),
            (2.0, 80, -40),
        ] {
            assert_eq!(physical_to_logical(x, y, scale), PointF::new(40.0, -20.0));
        }
    }

    #[test]
    fn unpacks_signed_mouse_coordinates() {
        let packed = LPARAM(((-20_i16 as u16 as isize) << 16) | (-40_i16 as u16 as isize));
        assert_eq!(message_point(packed), POINT { x: -40, y: -20 });
    }
}
