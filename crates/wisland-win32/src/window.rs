use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{
            BOOL, CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE,
            HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SetLastError, WPARAM,
        },
        Graphics::Gdi::{
            ClientToScreen, CreatePolygonRgn, CreateRectRgn, DeleteObject, EnumDisplayMonitors,
            GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW,
            MonitorFromPoint, MonitorFromWindow, ScreenToClient, SetWindowRgn, WINDING,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{CreateMutexW, GetCurrentProcess},
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForSystem,
                GetDpiForWindow, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
                SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT,
                TrackMouseEvent, VK_LBUTTON, VK_RBUTTON,
            },
            Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, PCWSTR, w},
};
use wisland_core::shape::{PathCmd, PointF, RectF, flatten_path};

use crate::{
    Win32Error,
    tray::{self, TrayMenuItem},
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AttachConsole(dw_process_id: u32) -> i32;
}

#[repr(C)]
struct CompositionForm {
    dw_style: u32,
    pt_current_pos: POINT,
    rc_area: RECT,
}

#[repr(C)]
struct CandidateForm {
    dw_index: u32,
    dw_style: u32,
    pt_current_pos: POINT,
    rc_area: RECT,
}

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmGetContext(hwnd: HWND) -> isize;
    fn ImmGetCompositionStringW(himc: isize, index: u32, lp_buf: *mut u8, dw_buf_len: u32) -> i32;
    fn ImmSetCompositionWindow(himc: isize, lp_comp_form: *const CompositionForm) -> BOOL;
    fn ImmSetCandidateWindow(himc: isize, lp_candidate: *const CandidateForm) -> BOOL;
    fn ImmReleaseContext(hwnd: HWND, himc: isize) -> BOOL;
}

const CFS_POINT: u32 = 0x0002;
const CFS_CANDIDATEPOS: u32 = 0x0040;
const WM_IME_STARTCOMPOSITION: u32 = 0x010D;
const WM_IME_ENDCOMPOSITION: u32 = 0x010E;
const WM_IME_COMPOSITION: u32 = 0x010F;
const GCS_COMPSTR: u32 = 0x0008;
const GCS_RESULTSTR: u32 = 0x0800;

unsafe fn read_ime_string(himc: isize, index: u32) -> Vec<u16> {
    let bytes = unsafe { ImmGetCompositionStringW(himc, index, std::ptr::null_mut(), 0) };
    if bytes <= 0 {
        return Vec::new();
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let written =
        unsafe { ImmGetCompositionStringW(himc, index, buf.as_mut_ptr() as *mut u8, bytes as u32) };
    if written <= 0 {
        return Vec::new();
    }
    buf.truncate((written as usize) / 2);
    buf
}

unsafe fn apply_ime_pos(hwnd: HWND, x: i32, y: i32) {
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc != 0 {
        let comp = CompositionForm {
            dw_style: CFS_POINT,
            pt_current_pos: POINT { x, y },
            rc_area: RECT::default(),
        };
        let cand = CandidateForm {
            dw_index: 0,
            dw_style: CFS_CANDIDATEPOS,
            pt_current_pos: POINT { x, y },
            rc_area: RECT::default(),
        };
        unsafe {
            let _ = ImmSetCompositionWindow(himc, &comp);
            let _ = ImmSetCandidateWindow(himc, &cand);
            let _ = ImmReleaseContext(hwnd, himc);
        }
    }
}

/// Enables process-wide Per-Monitor DPI Awareness v2 so Win32 window bounds,
/// `SetWindowRgn`, hit-testing, GDI screen capture, and Direct2D/DirectComposition
/// all share one consistent physical-pixel coordinate space.
pub fn enable_per_monitor_dpi() {
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE);
        }
    }
}

/// Attaches to the parent console when launched from a terminal in `windows_subsystem = "windows"` builds.
pub fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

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
        left_down: bool,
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
        logical: PointF,
    },
    MouseLeave,
    CancelPointer,
    Hotkey {
        id: i32,
    },
    TrayCommand {
        id: u16,
    },
    FilesDropped(Vec<PathBuf>),
    TextDropped(String),
    ShellFlash {
        hwnd: isize,
    },
    Wake,
    PowerChanged,
    ClockChanged,
    DisplayChanged,
    DeviceChanged {
        arrived: bool,
        bluetooth: bool,
    },
    DpiChanged {
        scale: f32,
    },
    Resized,
    TextInput(u32),
    ImePreedit(String),
    SaveShortcut,
    Escape,
    Quit,
}

#[derive(Default)]
struct WindowState {
    hwnd: Cell<HWND>,
    scale: Cell<f32>,
    tracking: Cell<bool>,
    releasing_capture: Cell<bool>,
    passthrough: Cell<bool>,
    click_through: Cell<bool>,
    clipboard_changed: Cell<bool>,
    text_focus: Cell<bool>,
    high_surrogate: Cell<Option<u16>>,
    ime_pos: Cell<Option<(i32, i32)>>,
    last_topmost_check: Cell<Option<(isize, bool, Instant)>>,
    panel: bool,
    shellhook_msg: Cell<u32>,
    hit_test: RefCell<Option<HitTestFn>>,
    events: RefCell<Vec<WinEvent>>,
    tray_menu: RefCell<Option<Rc<[TrayMenuItem]>>>,
}

pub struct IslandWindow {
    state: Rc<WindowState>,
    ole_drop: bool,
    dev_notify: Option<HDEVNOTIFY>,
}

#[path = "knowledge_drop.rs"]
mod knowledge_drop;

#[path = "desktop_watch.rs"]
mod desktop_watch;
pub use desktop_watch::DesktopWatch;

pub struct IslandInstance(HANDLE);

impl IslandInstance {
    /// Returns no guard after notifying the instance already holding this name.
    pub fn acquire(title: &str) -> Result<Option<Self>, Win32Error> {
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let name: Vec<u16> = "Local\\"
            .encode_utf16()
            .chain(title.iter().copied())
            .collect();
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr()))? };
        let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let guard = Self(handle);
        if existing {
            if let Ok(hwnd) = unsafe { FindWindowW(WINDOW_CLASS, PCWSTR(title.as_ptr())) } {
                let _ = unsafe { PostMessageW(hwnd, WM_WISLAND_WAKE, WPARAM(0), LPARAM(0)) };
            }
            return Ok(None);
        }
        Ok(Some(guard))
    }
}

impl Drop for IslandInstance {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl IslandWindow {
    pub fn new(logical_w: f32, logical_h: f32, title: &str) -> Result<Self, Win32Error> {
        Self::create(logical_w, logical_h, title, false, false)
    }

    pub fn new_panel(logical_w: f32, logical_h: f32, title: &str) -> Result<Self, Win32Error> {
        Self::create(logical_w, logical_h, title, true, false)
    }

    /// Per-pixel alpha supplied by UpdateLayeredWindow instead of DirectComposition.
    pub fn new_layered(
        logical_w: f32,
        logical_h: f32,
        title: &str,
        panel: bool,
    ) -> Result<Self, Win32Error> {
        Self::create(logical_w, logical_h, title, panel, true)
    }

    fn create(
        logical_w: f32,
        logical_h: f32,
        title: &str,
        panel: bool,
        layered: bool,
    ) -> Result<Self, Win32Error> {
        let _dpi = PhysicalDpiContext::enter();
        let scale = dpi_scale(unsafe { GetDpiForSystem() });
        let width = physical_extent(logical_w, scale)?;
        let height = physical_extent(logical_h, scale)?;
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
        register_class(instance)?;
        let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        let backing = if layered {
            WS_EX_LAYERED
        } else {
            WS_EX_NOREDIRECTIONBITMAP
        };
        let (extended, style) = if panel {
            (backing | WS_EX_APPWINDOW, WS_POPUP | WS_THICKFRAME)
        } else {
            (
                backing | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                WS_POPUP,
            )
        };
        let hwnd = unsafe {
            CreateWindowExW(
                extended,
                WINDOW_CLASS,
                PCWSTR(title.as_ptr()),
                style,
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
        let mut window = Self {
            ole_drop: false,
            dev_notify: None,
            state: Rc::new(WindowState {
                panel,
                ..Default::default()
            }),
        };
        window.state.hwnd.set(hwnd);
        if !panel {
            window.ole_drop = knowledge_drop::register(&window.state);
            if !window.ole_drop {
                unsafe { DragAcceptFiles(hwnd, true) };
            }
        }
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
        if panel {
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
                )
            };
        } else {
            let msg = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
            if msg != 0 && unsafe { RegisterShellHookWindow(hwnd) }.as_bool() {
                window.state.shellhook_msg.set(msg);
            }
            window.dev_notify = register_device_notifications(hwnd);
        }
        Ok(window)
    }

    pub fn set_panel_mica(&self, dark: bool) -> bool {
        crate::material::backdrop(
            self.state.hwnd.get(),
            dark,
            windows::Win32::Graphics::Dwm::DWMSBT_MAINWINDOW,
            -1,
        )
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

    pub fn resize_viewport(&self, width: f32, height: f32) -> bool {
        self.place_viewport(self.screen_origin(), width, height)
    }

    /// Commit origin and bounds in one transaction. Copying the previous
    /// client pixels during a resize leaves a displaced island for one frame.
    pub fn place_viewport(&self, (x, y): (i32, i32), width: f32, height: f32) -> bool {
        let _dpi = PhysicalDpiContext::enter();
        let scale = self.dpi_scale();
        let (Ok(w), Ok(h)) = (
            physical_extent(width, scale),
            physical_extent(height, scale),
        ) else {
            return false;
        };
        unsafe {
            SetWindowPos(
                self.state.hwnd.get(),
                None,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_NOZORDER,
            )
            .is_ok()
        }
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

    pub fn screen_origin(&self) -> (i32, i32) {
        let _dpi = PhysicalDpiContext::enter();
        let mut origin = POINT::default();
        let _ = unsafe { ClientToScreen(self.state.hwnd.get(), &mut origin) };
        (origin.x, origin.y)
    }

    pub fn monitor_work_rect(index: usize, name: &str) -> (RectF, f32) {
        let monitors = available_monitors();
        let named = monitors
            .iter()
            .find(|(info, _)| monitor_name(info).eq_ignore_ascii_case(name));
        let Some((info, scale)) = named
            .or_else(|| monitors.get(index))
            .or_else(|| monitors.first())
        else {
            return (
                Self::primary_monitor_work_rect(),
                dpi_scale(unsafe { GetDpiForSystem() }),
            );
        };
        (logical_work_rect(info, *scale), *scale)
    }

    pub fn monitor_names() -> Vec<String> {
        available_monitors()
            .iter()
            .map(|(info, _)| monitor_name(info))
            .collect()
    }

    pub fn refresh_hz(&self) -> u32 {
        use windows::Win32::Graphics::Gdi::{
            DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
        };
        let monitor = unsafe { MonitorFromWindow(self.state.hwnd.get(), MONITOR_DEFAULTTONEAREST) };
        let Some((info, _)) = monitor_info(monitor) else {
            return 60;
        };
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if unsafe {
            EnumDisplaySettingsW(
                PCWSTR(info.szDevice.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut mode,
            )
        }
        .as_bool()
        {
            mode.dmDisplayFrequency
        } else {
            60
        }
    }

    pub fn display_bounds(&self, full: bool) -> Option<RectF> {
        let _dpi = PhysicalDpiContext::enter();
        let monitor = unsafe { MonitorFromWindow(self.state.hwnd.get(), MONITOR_DEFAULTTONEAREST) };
        let (info, dpi) = monitor_info(monitor)?;
        Some(logical_monitor_rect(
            if full {
                info.monitorInfo.rcMonitor
            } else {
                info.monitorInfo.rcWork
            },
            dpi,
        ))
    }

    /// Takes a physical desktop point and returns the work area in that display's logical units.
    pub fn monitor_at(screen: PointF) -> Option<(RectF, f32, String)> {
        let _dpi = PhysicalDpiContext::enter();
        let point = POINT {
            x: screen.x.round() as i32,
            y: screen.y.round() as i32,
        };
        let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
        let (info, scale) = monitor_info(monitor)?;
        Some((logical_work_rect(&info, scale), scale, monitor_name(&info)))
    }

    pub fn foreground_window() -> isize {
        unsafe { GetForegroundWindow().0 as isize }
    }

    pub fn cursor_position() -> Option<PointF> {
        let _dpi = PhysicalDpiContext::enter();
        let mut point = POINT::default();
        unsafe { GetCursorPos(&mut point) }.ok()?;
        Some(PointF::new(point.x as f32, point.y as f32))
    }

    pub fn left_button_down() -> bool {
        let key = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } == 0 {
            VK_LBUTTON
        } else {
            VK_RBUTTON
        };
        (unsafe { GetAsyncKeyState(i32::from(key.0)) }) < 0
    }

    pub fn show(&self) {
        let _ = unsafe { ShowWindow(self.state.hwnd.get(), SW_SHOWNOACTIVATE) };
    }

    pub fn raise_panel(&self) {
        if self.state.panel {
            let hwnd = self.state.hwnd.get();
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
            }
        }
    }

    pub fn hide(&self) {
        let _ = unsafe { ShowWindow(self.state.hwnd.get(), SW_HIDE) };
    }

    pub fn set_hit_test(&self, cb: HitTestFn) {
        self.state.hit_test.replace(Some(cb));
    }

    /// HTTRANSPARENT alone cannot route clicks to another application's thread.
    /// Clip the native window itself, using the same closed path as Direct2D.
    pub fn set_compact_region(&self, body: &[PathCmd]) -> bool {
        let scale = self.dpi_scale();
        let points: Vec<_> = flatten_path(body, 0.25 / scale)
            .into_iter()
            .map(|p| POINT {
                x: (p.x * scale).round() as i32,
                y: (p.y * scale).round() as i32,
            })
            .collect();
        if points.len() < 3 {
            return false;
        }
        unsafe {
            let region = CreatePolygonRgn(&points, WINDING);
            if region.is_invalid() {
                return false;
            }
            if SetWindowRgn(self.state.hwnd.get(), region, false) == 0 {
                let _ = DeleteObject(region);
                return false;
            }
        }
        true
    }

    /// Expanded panels keep room for the outer shadow and edge fillets.
    pub fn set_input_region(&self, rect: RectF) {
        let scale = self.state.scale.get().max(0.5);
        let (pw, ph) = self.physical_size();
        let pad = 20.0;
        let left = ((rect.x - pad) * scale).floor().clamp(0.0, pw as f32) as i32;
        let top = ((rect.y - pad) * scale).floor().clamp(0.0, ph as f32) as i32;
        let right = ((rect.x + rect.w + pad) * scale)
            .ceil()
            .clamp(0.0, pw as f32) as i32;
        let bottom = ((rect.y + rect.h + pad) * scale)
            .ceil()
            .clamp(0.0, ph as f32) as i32;
        unsafe {
            let rgn = CreateRectRgn(left, top, right.max(left + 1), bottom.max(top + 1));
            if !rgn.is_invalid() {
                // SetWindowRgn takes ownership of `rgn` on success.
                if SetWindowRgn(self.state.hwnd.get(), rgn, false) == 0 {
                    let _ = DeleteObject(rgn);
                }
            }
        }
    }

    /// Clears any OS-level input region restriction (used briefly during active dragging).
    pub fn clear_input_region(&self) {
        unsafe {
            let _ = SetWindowRgn(self.state.hwnd.get(), None, false);
        }
    }

    pub fn set_keep_on_top(&self, on: bool) {
        self.state.last_topmost_check.set(None);
        self.apply_topmost(on);
    }

    fn apply_topmost(&self, on: bool) {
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

    pub fn maintain_topmost(&self, fg: crate::ForegroundWindowState, now: Instant) {
        let last = &self.state.last_topmost_check;
        if !fg.is_non_topmost_app {
            last.set(None);
            return;
        }
        // Check immediately on focus/maximize changes, then at most once per second.
        if let Some((hwnd, maximized, at)) = last.get()
            && hwnd == fg.hwnd
            && maximized == fg.is_maximized
            && now.duration_since(at) < Duration::from_secs(1)
        {
            return;
        }
        last.set(Some((fg.hwnd, fg.is_maximized, now)));
        let island = self.state.hwnd.get();
        let foreground = HWND(fg.hwnd as *mut _);
        unsafe {
            if IsWindowVisible(island).as_bool()
                && (GetWindowLongPtrW(island, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0
                    || crate::system::is_above(foreground, island))
                && GetForegroundWindow() == foreground
            {
                self.apply_topmost(true);
            }
        }
    }

    /// Anchors the Windows IME composition & candidate window to a logical DIP
    /// coordinate inside this window so Chinese/CJK input popups appear right
    /// below the active inline text field instead of the top-left corner.
    pub fn set_ime_position(&self, logical_x: f32, logical_y: f32) {
        let hwnd = self.state.hwnd.get();
        if hwnd.0.is_null() {
            return;
        }
        let dpi = self.state.scale.get().max(1.0);
        let px = (logical_x * dpi).round() as i32;
        let py = (logical_y * dpi).round() as i32;
        self.state.ime_pos.set(Some((px, py)));
        unsafe { apply_ime_pos(hwnd, px, py) };
    }

    pub fn set_text_focus(&self, active: bool) {
        if !active {
            self.state.high_surrogate.set(None);
        }
        if self.state.panel {
            return;
        }
        let hwnd = self.state.hwnd.get();
        if hwnd.0.is_null() {
            return;
        }
        self.state.text_focus.set(active);
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if active {
                let next = ex & !WS_EX_NOACTIVATE.0;
                if next != ex {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
                }
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
            } else {
                let next = ex | WS_EX_NOACTIVATE.0;
                if next != ex {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
                }
            }
        }
    }

    pub fn set_passthrough(&self, on: bool) {
        self.state.passthrough.set(on);
        self.update_transparency();
    }

    /// Temporary pass-through while the window has no native contour.
    pub fn set_click_through(&self, on: bool) {
        if self.state.click_through.replace(on) != on {
            self.update_transparency();
        }
    }

    fn update_transparency(&self) {
        let on = self.state.passthrough.get() || self.state.click_through.get();
        let hwnd = self.state.hwnd.get();
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let bit = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                if on { style | bit } else { style & !bit },
            );
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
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

    /// Interrupt the UI wait without activating or expanding the window.
    pub fn wake_for_redraw(hwnd: isize) {
        if hwnd != 0 {
            let _ = unsafe { PostMessageW(HWND(hwnd as _), WM_NULL, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Wake immediately on input even if the island has no pending animation.
    pub fn wait_for_input(timeout_ms: u32) {
        use windows::Win32::UI::WindowsAndMessaging::{
            MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, QS_ALLINPUT,
        };
        unsafe {
            MsgWaitForMultipleObjectsEx(None, timeout_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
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

    pub fn set_tray_menu(&self, items: Vec<TrayMenuItem>) {
        *self.state.tray_menu.borrow_mut() = Some(items.into());
    }

    pub fn show_context_menu(&self) {
        let menu = self.state.tray_menu.borrow().clone();
        if let Some(menu) = menu {
            tray::show_menu(self.state.hwnd.get(), &menu);
        }
    }

    pub fn choose_color(
        &self,
        initial: wisland_core::theme::Rgba,
    ) -> Option<wisland_core::theme::Rgba> {
        use windows::Win32::Foundation::COLORREF;
        use windows::Win32::UI::Controls::Dialogs::{
            CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
        };
        let mut custom = [COLORREF(0xffffff); 16];
        let mut dialog = CHOOSECOLORW {
            lStructSize: size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: self.state.hwnd.get(),
            rgbResult: COLORREF(u32::from_le_bytes([initial.r, initial.g, initial.b, 0])),
            lpCustColors: custom.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN,
            ..Default::default()
        };
        if !unsafe { ChooseColorW(&mut dialog) }.as_bool() {
            return None;
        }
        let [r, g, b, _] = dialog.rgbResult.0.to_le_bytes();
        Some(wisland_core::theme::Rgba::new(r, g, b, 255))
    }

    pub fn choose_menu(&self, items: &[TrayMenuItem]) -> Option<u16> {
        tray::choose_menu(self.state.hwnd.get(), items)
    }

    pub fn set_mouse_capture(&self) {
        unsafe {
            SetCapture(self.state.hwnd.get());
        }
    }

    pub fn release_mouse_capture(&self) {
        // ReleaseCapture sends WM_CAPTURECHANGED synchronously. Enqueuing a
        // cancellation for our own release can cancel the next fast click.
        self.state.releasing_capture.set(true);
        let _ = unsafe { ReleaseCapture() };
        self.state.releasing_capture.set(false);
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

fn available_monitors() -> Vec<(MONITORINFOEXW, f32)> {
    let _dpi = PhysicalDpiContext::enter();
    let mut monitors = Vec::<(MONITORINFOEXW, f32)>::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM((&mut monitors as *mut Vec<(MONITORINFOEXW, f32)>) as isize),
        );
    }
    monitors.sort_by_key(|(info, _)| info.monitorInfo.dwFlags & 1 == 0);
    monitors
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _dc: HDC,
    _bounds: *mut RECT,
    context: LPARAM,
) -> BOOL {
    let monitors = unsafe { &mut *(context.0 as *mut Vec<(MONITORINFOEXW, f32)>) };
    if let Some(info) = monitor_info(monitor) {
        monitors.push(info);
    }
    BOOL(1)
}

fn monitor_info(monitor: HMONITOR) -> Option<(MONITORINFOEXW, f32)> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let info_ptr = (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>();
    if unsafe { GetMonitorInfoW(monitor, info_ptr) }.as_bool() {
        let mut x = 96;
        let mut y = 96;
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
        return Some((info, dpi_scale(x)));
    }
    None
}

fn monitor_name(info: &MONITORINFOEXW) -> String {
    let end = info
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDevice.len());
    String::from_utf16_lossy(&info.szDevice[..end])
}

fn logical_work_rect(info: &MONITORINFOEXW, dpi: f32) -> RectF {
    logical_monitor_rect(info.monitorInfo.rcWork, dpi)
}

fn logical_monitor_rect(rect: RECT, dpi: f32) -> RectF {
    RectF {
        x: rect.left as f32 / dpi,
        y: rect.top as f32 / dpi,
        w: (rect.right - rect.left) as f32 / dpi,
        h: (rect.bottom - rect.top) as f32 / dpi,
    }
}

impl Drop for IslandWindow {
    fn drop(&mut self) {
        let hwnd = self.state.hwnd.get();
        if let Some(handle) = self.dev_notify.take() {
            let _ = unsafe { UnregisterDeviceNotification(handle) };
        }
        if self.ole_drop {
            knowledge_drop::unregister(hwnd);
        }
        if !hwnd.is_invalid() {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }
}

fn register_device_notifications(hwnd: HWND) -> Option<HDEVNOTIFY> {
    #[repr(C)]
    struct DevBroadcastDeviceInterfaceW {
        dbcc_size: u32,
        dbcc_devicetype: u32,
        dbcc_reserved: u32,
        dbcc_classguid: windows::core::GUID,
        dbcc_name: [u16; 1],
    }
    const DBT_DEVTYP_DEVICEINTERFACE: u32 = 0x0000_0005;
    let filter = DevBroadcastDeviceInterfaceW {
        dbcc_size: size_of::<DevBroadcastDeviceInterfaceW>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
        dbcc_reserved: 0,
        dbcc_classguid: windows::core::GUID::zeroed(),
        dbcc_name: [0],
    };
    let flags = REGISTER_NOTIFICATION_FLAGS(
        DEVICE_NOTIFY_WINDOW_HANDLE.0 | DEVICE_NOTIFY_ALL_INTERFACE_CLASSES.0,
    );
    unsafe {
        RegisterDeviceNotificationW(
            HANDLE(hwnd.0),
            (&filter as *const DevBroadcastDeviceInterfaceW).cast(),
            flags,
        )
    }
    .ok()
}

/// Returns `Some(is_bluetooth)` for real USB/Bluetooth/volume device events, or `None` to ignore.
fn classify_device_event(lparam: LPARAM) -> Option<bool> {
    #[repr(C)]
    struct DevBroadcastHdr {
        dbch_size: u32,
        dbch_devicetype: u32,
        dbch_reserved: u32,
    }
    #[repr(C)]
    struct DevBroadcastDeviceInterfaceW {
        dbcc_size: u32,
        dbcc_devicetype: u32,
        dbcc_reserved: u32,
        dbcc_classguid: windows::core::GUID,
        dbcc_name: [u16; 1],
    }
    const DBT_DEVTYP_VOLUME: u32 = 0x0000_0002;
    const DBT_DEVTYP_DEVICEINTERFACE: u32 = 0x0000_0005;
    if lparam.0 == 0 {
        return None;
    }
    let hdr = unsafe { &*(lparam.0 as *const DevBroadcastHdr) };
    match hdr.dbch_devicetype {
        DBT_DEVTYP_VOLUME => Some(false),
        DBT_DEVTYP_DEVICEINTERFACE => {
            let iface = unsafe { &*(lparam.0 as *const DevBroadcastDeviceInterfaceW) };
            let name_ptr = iface.dbcc_name.as_ptr();
            let mut len = 0usize;
            while len < 512 && unsafe { *name_ptr.add(len) } != 0 {
                len += 1;
            }
            let path =
                String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name_ptr, len) })
                    .to_ascii_uppercase();
            if path.contains("BTHENUM") || path.contains("BTHLE") || path.contains("BTH") {
                Some(true)
            } else if path.contains("USB") || path.contains("HID") || path.contains("USBSTOR") {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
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
        WM_CLIPBOARDUPDATE => {
            state.clipboard_changed.set(true);
            return LRESULT(0);
        }
        WM_NCCALCSIZE if state.panel => return LRESULT(0),
        WM_GETMINMAXINFO if state.panel && lparam.0 != 0 => {
            let bound = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let dpi = state.scale.get();
            bound.ptMinTrackSize.x = (780.0 * dpi).round() as i32;
            bound.ptMinTrackSize.y = (540.0 * dpi).round() as i32;
            return LRESULT(0);
        }
        WM_SIZE if state.panel => WinEvent::Resized,
        WM_IME_STARTCOMPOSITION if state.panel || state.text_focus.get() => {
            if let Some((px, py)) = state.ime_pos.get() {
                unsafe { apply_ime_pos(hwnd, px, py) };
            }
            // Swallow so Windows does NOT draw its legacy white floating composition box;
            // we render the preedit string inline inside our Direct2D input field.
            return LRESULT(0);
        }
        WM_IME_COMPOSITION if state.panel || state.text_focus.get() => {
            if let Some((px, py)) = state.ime_pos.get() {
                unsafe { apply_ime_pos(hwnd, px, py) };
            }
            let flags = lparam.0 as u32;
            let himc = unsafe { ImmGetContext(hwnd) };
            if himc != 0 {
                let mut handled = false;
                let mut events = state.events.borrow_mut();
                if flags == 0 {
                    events.push(WinEvent::ImePreedit(String::new()));
                    handled = true;
                }
                if flags & GCS_RESULTSTR != 0 {
                    let committed = unsafe { read_ime_string(himc, GCS_RESULTSTR) };
                    if !committed.is_empty() {
                        events.push(WinEvent::ImePreedit(String::new()));
                        state.high_surrogate.set(None);
                        for ch in char::decode_utf16(committed).flatten() {
                            events.push(WinEvent::TextInput(ch as u32));
                        }
                        handled = true;
                    }
                }
                if flags & GCS_COMPSTR != 0 {
                    let comp = unsafe { read_ime_string(himc, GCS_COMPSTR) };
                    let preedit = String::from_utf16_lossy(&comp);
                    events.push(WinEvent::ImePreedit(preedit));
                    handled = true;
                }
                unsafe {
                    let _ = ImmReleaseContext(hwnd, himc);
                }
                if handled {
                    return LRESULT(0);
                }
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        WM_IME_ENDCOMPOSITION if state.panel || state.text_focus.get() => {
            WinEvent::ImePreedit(String::new())
        }
        WM_CHAR if state.panel || state.text_focus.get() => {
            let unit = wparam.0 as u16;
            let high = state.high_surrogate.take();
            if (0xd800..=0xdbff).contains(&unit) {
                state.high_surrogate.set(Some(unit));
                return LRESULT(0);
            }
            let Some(ch) = char::decode_utf16(high.into_iter().chain([unit]))
                .flatten()
                .next()
            else {
                return LRESULT(0);
            };
            WinEvent::TextInput(ch as u32)
        }
        WM_KEYDOWN if (state.panel || state.text_focus.get()) && wparam.0 as u32 == 0x1b => {
            WinEvent::Escape
        }
        WM_KILLFOCUS if !state.panel && state.text_focus.get() => {
            state.high_surrogate.set(None);
            state.text_focus.set(false);
            unsafe {
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                let next = ex | WS_EX_NOACTIVATE.0;
                if next != ex {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
                }
            }
            WinEvent::Escape
        }
        WM_KEYDOWN
            if state.panel
                && wparam.0 as u32 == 0x53
                && (unsafe { GetAsyncKeyState(0x11) }) < 0 =>
        {
            WinEvent::SaveShortcut
        }
        WM_NCHITTEST => {
            let mut client = message_point(lparam);
            if state.panel && unsafe { ScreenToClient(hwnd, &mut client) }.as_bool() {
                let mut rect = RECT::default();
                if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
                    let margin = (6.0 * state.scale.get()).round() as i32;
                    let left = client.x < margin;
                    let right = client.x >= rect.right - margin;
                    let top = client.y < margin;
                    let bottom = client.y >= rect.bottom - margin;
                    let code = match (left, right, top, bottom) {
                        (true, _, true, _) => HTTOPLEFT as i32,
                        (_, true, true, _) => HTTOPRIGHT as i32,
                        (true, _, _, true) => HTBOTTOMLEFT as i32,
                        (_, true, _, true) => HTBOTTOMRIGHT as i32,
                        (true, _, _, _) => HTLEFT as i32,
                        (_, true, _, _) => HTRIGHT as i32,
                        (_, _, true, _) => HTTOP as i32,
                        (_, _, _, true) => HTBOTTOM as i32,
                        _ if client.y < (48.0 * state.scale.get()) as i32
                            && client.x < rect.right - (94.0 * state.scale.get()) as i32 =>
                        {
                            HTCAPTION as i32
                        }
                        _ => HTCLIENT as i32,
                    };
                    return LRESULT(code as isize);
                }
                return LRESULT(HTCLIENT as isize);
            }
            // The cursor may have entered the glass since the last render.
            // Trust this message's coordinates over temporary margin pass-through,
            // but always honor the user's explicit pass-through setting.
            let cb = state.hit_test.borrow().clone();
            let hit = !state.passthrough.get()
                && unsafe { ScreenToClient(hwnd, &mut client) }.as_bool()
                && cb.map_or(!state.click_through.get(), |cb| {
                    catch_unwind(AssertUnwindSafe(|| {
                        cb(physical_to_logical(client.x, client.y, state.scale.get()))
                    }))
                    .unwrap_or(false)
                });
            return LRESULT((if hit { HTCLIENT as i32 } else { HTTRANSPARENT }) as isize);
        }
        WM_MOUSEACTIVATE if !state.panel && !state.text_focus.get() => {
            return LRESULT(MA_NOACTIVATE as isize);
        }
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
                    // MK_LBUTTON is the logical primary button in a mouse message.
                    WinEvent::MouseMove {
                        logical,
                        screen,
                        left_down: wparam.0 & 1 != 0,
                    }
                }
                WM_LBUTTONDOWN => {
                    if state.panel {
                        unsafe {
                            let _ = SetFocus(hwnd);
                        }
                    }
                    WinEvent::MouseDown {
                        button: MouseButton::Left,
                        logical,
                        screen,
                    }
                }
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
        WM_CANCELMODE => {
            let _ = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            WinEvent::CancelPointer
        }
        WM_CAPTURECHANGED if state.releasing_capture.get() => return LRESULT(0),
        WM_CAPTURECHANGED => WinEvent::CancelPointer,
        WM_MOUSEWHEEL => {
            let mut client = message_point(lparam);
            if !unsafe { ScreenToClient(hwnd, &mut client) }.as_bool() {
                return LRESULT(0);
            }
            WinEvent::MouseWheel {
                delta: (wparam.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32,
                logical: physical_to_logical(client.x, client.y, state.scale.get()),
            }
        }
        WM_HOTKEY => WinEvent::Hotkey {
            id: wparam.0 as i32,
        },
        WM_TIMECHANGE => WinEvent::ClockChanged,
        WM_DISPLAYCHANGE => WinEvent::DisplayChanged,
        WM_POWERBROADCAST => {
            const PBT_APMRESUMESUSPEND: usize = 0x0007;
            const PBT_APMPOWERSTATUSCHANGE: usize = 0x000A;
            const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
            match wparam.0 {
                PBT_APMPOWERSTATUSCHANGE => WinEvent::PowerChanged,
                PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC => WinEvent::DisplayChanged,
                _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_DEVICECHANGE => {
            const DBT_DEVICEARRIVAL: usize = 0x8000;
            const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;
            match wparam.0 {
                DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE => {
                    let arrived = wparam.0 == DBT_DEVICEARRIVAL;
                    if let Some(bluetooth) = classify_device_event(lparam) {
                        WinEvent::DeviceChanged { arrived, bluetooth }
                    } else {
                        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                    }
                }
                _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_WISLAND_WAKE => WinEvent::Wake,
        WM_WISLAND_TRAY_COMMAND => WinEvent::TrayCommand {
            id: wparam.0 as u16,
        },
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            let paths = dropped_paths(hdrop);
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
        other if other != 0 && other == state.shellhook_msg.get() => {
            const HSHELL_FLASH: usize = 0x8006;
            if wparam.0 == HSHELL_FLASH && lparam.0 != 0 {
                WinEvent::ShellFlash { hwnd: lparam.0 }
            } else {
                return LRESULT(0);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    };
    let mut events = state.events.borrow_mut();
    // Preserve all button, wheel and drag boundaries. Intermediate hover
    // coordinates cannot be displayed before the next render anyway.
    if matches!(
        event,
        WinEvent::MouseMove {
            left_down: false,
            ..
        }
    ) && matches!(
        events.last(),
        Some(WinEvent::MouseMove {
            left_down: false,
            ..
        })
    ) {
        events.pop();
    }
    events.push(event);
    // Acknowledge handled power broadcasts to Windows.
    LRESULT(isize::from(msg == WM_POWERBROADCAST))
}

pub(crate) fn dropped_paths(hdrop: HDROP) -> Vec<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    (0..count)
        .filter_map(|index| {
            let len = unsafe { DragQueryFileW(hdrop, index, None) } as usize;
            if len == 0 {
                return None;
            }
            let mut buffer = vec![0; len + 1];
            let copied = unsafe { DragQueryFileW(hdrop, index, Some(&mut buffer)) } as usize;
            (copied > 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..copied])))
        })
        .collect()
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

/// Process-wide counters in MiB. Shared DLL pages belong to the total working
/// set, while private commit also includes pages not currently resident.
#[derive(Clone, Copy, Debug)]
pub struct ProcessUsage {
    pub working_set: f64,
    pub private_working_set: f64,
    pub private_commit: f64,
    pub cpu_seconds: f64,
}

pub fn process_usage() -> Option<ProcessUsage> {
    use windows::Win32::{
        Foundation::FILETIME,
        System::{ProcessStatus::PROCESS_MEMORY_COUNTERS_EX2, Threading::GetProcessTimes},
    };
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        let process = GetCurrentProcess();
        GetProcessMemoryInfo(
            process,
            std::ptr::from_mut(&mut counters).cast(),
            counters.cb,
        )
        .ok()?;
        GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user).ok()?;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let mib = |bytes: usize| bytes as f64 / 1_048_576.;
    Some(ProcessUsage {
        working_set: mib(counters.WorkingSetSize),
        private_working_set: mib(counters.PrivateWorkingSetSize),
        private_commit: mib(counters.PrivateUsage),
        cpu_seconds: (ticks(kernel) + ticks(user)) as f64 / 10_000_000.,
    })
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
    fn wm_char_combines_surrogates_across_pumps() {
        let panel = IslandWindow::new_panel(80., 60., "unicode test").unwrap();
        let mut text = String::new();
        for unit in "A𠮷😄中".encode_utf16() {
            unsafe {
                SendMessageW(
                    panel.state.hwnd.get(),
                    WM_CHAR,
                    WPARAM(unit as usize),
                    LPARAM(1),
                );
            }
            for event in panel.pump_events() {
                if let WinEvent::TextInput(scalar) = event {
                    text.push(char::from_u32(scalar).unwrap());
                }
            }
        }
        assert_eq!(text, "A𠮷😄中");
    }

    #[test]
    fn topmost_order_ignores_a_second_island_above_both_windows() {
        let island = IslandWindow::new(80., 20., "island").unwrap();
        let app = IslandWindow::new(80., 20., "app").unwrap();
        let peer = IslandWindow::new(80., 20., "peer").unwrap();
        let a = island.state.hwnd.get();
        let b = app.state.hwnd.get();
        let c = peer.state.hwnd.get();
        // Both have WS_EX_TOPMOST, so only the actual order distinguishes them.
        app.set_keep_on_top(true);
        peer.set_keep_on_top(true);
        assert!(crate::system::is_above(b, a));
        island.set_keep_on_top(true);
        peer.set_keep_on_top(true);
        assert!(crate::system::is_above(c, a));
        assert!(!crate::system::is_above(b, a));
    }

    #[test]
    fn topmost_check_reacts_to_maximize_and_skips_ineligible_foregrounds() {
        let island = IslandWindow::new(80., 20., "island").unwrap();
        let mut fg = crate::ForegroundWindowState {
            hwnd: island.hwnd(),
            is_non_topmost_app: true,
            ..Default::default()
        };
        let last = &island.state.last_topmost_check;
        let start = Instant::now();
        island.maintain_topmost(fg, start);
        island.maintain_topmost(fg, start + Duration::from_millis(250));
        assert_eq!(last.get(), Some((fg.hwnd, false, start)));
        fg.is_maximized = true;
        let changed = start + Duration::from_millis(500);
        island.maintain_topmost(fg, changed);
        assert_eq!(last.get(), Some((fg.hwnd, true, changed)));
        let retry = changed + Duration::from_secs(1);
        island.maintain_topmost(fg, retry);
        assert_eq!(last.get(), Some((fg.hwnd, true, retry)));
        island.maintain_topmost(crate::ForegroundWindowState::default(), retry);
        assert_eq!(last.get(), None);
    }

    #[test]
    fn display_and_resume_messages_request_a_refresh_without_battery_events() {
        let window = IslandWindow::new(240., 90., "display events").unwrap();
        let hwnd = window.state.hwnd.get();
        window.pump_events();
        unsafe {
            SendMessageW(hwnd, WM_DISPLAYCHANGE, WPARAM(32), LPARAM(0));
            for code in [0x0007, 0x0012, 0x000A] {
                let result = SendMessageW(hwnd, WM_POWERBROADCAST, WPARAM(code), LPARAM(0));
                assert_eq!(result.0, 1);
            }
        }
        let events: Vec<_> = window
            .pump_events()
            .into_iter()
            .filter(|e| matches!(e, WinEvent::DisplayChanged | WinEvent::PowerChanged))
            .collect();
        assert_eq!(
            events,
            [
                WinEvent::DisplayChanged,
                WinEvent::DisplayChanged,
                WinEvent::DisplayChanged,
                WinEvent::PowerChanged,
            ]
        );
    }

    #[test]
    fn mini_region_excludes_the_shadow_and_round_corners_on_all_edges() {
        use windows::Win32::Graphics::Gdi::{GetWindowRgn, PtInRegion};
        use wisland_core::shape::Edge;
        use wisland_core::state::{IslandGeometry, MINI_DEPTH, MINI_LENGTH};

        let _dpi = PhysicalDpiContext::enter();
        for layered in [false, true] {
            let window = IslandWindow::create(180., 180., "mini region", false, layered).unwrap();
            let scale = window.dpi_scale();
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                let (w, h) = if edge.is_horizontal() {
                    (MINI_LENGTH, MINI_DEPTH)
                } else {
                    (MINI_DEPTH, MINI_LENGTH)
                };
                let bounds = RectF {
                    x: 0.,
                    y: 0.,
                    w: 180.,
                    h: 180.,
                };
                let geom = IslandGeometry::new(bounds, edge, 0.5, w, h);
                assert!(window.set_compact_region(&geom.build_paths().body));
                unsafe {
                    let rgn = CreateRectRgn(0, 0, 0, 0);
                    let kind = GetWindowRgn(window.state.hwnd.get(), rgn);
                    let inside = |along, depth| {
                        let p = match edge {
                            Edge::Top => PointF::new(along, depth),
                            Edge::Bottom => PointF::new(along, bounds.h - depth),
                            Edge::Left => PointF::new(depth, along),
                            Edge::Right => PointF::new(bounds.w - depth, along),
                        };
                        PtInRegion(
                            rgn,
                            (p.x * scale).round() as i32,
                            (p.y * scale).round() as i32,
                        )
                        .as_bool()
                    };
                    let hits = [
                        inside(90., 5.),
                        inside(90., 12.),
                        inside(111., 9.),
                        inside(122., 4.),
                    ];
                    let _ = DeleteObject(rgn);
                    assert_ne!(kind.0, 0);
                    assert_eq!(
                        hits,
                        [true, false, false, false],
                        "{edge:?}, layered={layered}"
                    );
                }
            }
        }
    }

    #[test]
    fn fresh_hit_test_can_enter_glass_between_cursor_samples() {
        let window = IslandWindow::new(120., 40., "rapid entry").unwrap();
        let hwnd = window.state.hwnd.get();
        let hit = |x| unsafe {
            let mut pt = POINT { x, y: 10 };
            assert!(ClientToScreen(hwnd, &mut pt).as_bool());
            let coords = (pt.y << 16) | (pt.x & 0xffff);
            SendMessageW(hwnd, WM_NCHITTEST, WPARAM(0), LPARAM(coords as isize)).0 as i32
        };
        window.set_click_through(true);
        assert_eq!(hit(30), HTTRANSPARENT as i32);
        window.set_hit_test(Arc::new(|pt| pt.x >= 5.));
        assert_eq!(hit(0), HTTRANSPARENT as i32);
        assert_eq!(hit(30), HTCLIENT as i32);
        window.set_passthrough(true);
        assert_eq!(hit(30), HTTRANSPARENT as i32);
    }

    #[test]
    fn click_through_toggles_transparency_without_clearing_passthrough() {
        let window = IslandWindow::new(120., 40., "click through").unwrap();
        let transparent = || unsafe {
            GetWindowLongPtrW(window.state.hwnd.get(), GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0
                != 0
        };
        assert!(!transparent());
        window.set_click_through(true);
        assert!(transparent());
        window.set_click_through(false);
        assert!(!transparent());
        window.set_passthrough(true);
        window.set_click_through(false);
        assert!(transparent(), "passthrough must stay fully transparent");
        window.set_passthrough(false);
        assert!(!transparent());
    }

    #[test]
    fn reads_process_working_set() {
        assert!(process_working_set_mb() > 0.0);
        if let Some(usage) = process_usage() {
            assert!(usage.private_working_set <= usage.working_set);
            assert!(usage.private_commit > 0.);
        }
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
