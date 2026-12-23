use std::sync::Once;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, IsWindowEnabled, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::popup_theme_dark;

const CLASS_NAME: PCWSTR = w!("WislandDurationPicker");

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hover {
    None,
    Close,
    Focus,
    Break,
    Cancel,
    Ok,
    Col(usize),
}

struct State {
    values: [i32; 3], // [hours, minutes, seconds]
    limits: [i32; 3], // [24, 60, 60]
    is_break: bool,
    drag_col: Option<usize>,
    drag_start_y: i32,
    drag_start_val: i32,
    drag_px: f32,
    drag_moved: bool,
    hover: Hover,
    tracking: bool,
    dark: bool,
    glass: bool,
    scale: f32,
    font_title: HFONT,
    font_label: HFONT,
    font_big: HFONT,
    font_mid: HFONT,
    font_small: HFONT,
    font_btn: HFONT,
    done: bool,
    result: Option<(u32, bool)>,
}

impl State {
    fn s(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    fn total_seconds(&self) -> u32 {
        (self.values[0] * 3600 + self.values[1] * 60 + self.values[2]).max(0) as u32
    }

    fn step_col(&mut self, col: usize, delta: i32) {
        let max = self.limits[col];
        self.values[col] = (self.values[col] + delta).rem_euclid(max);
    }

    fn layout(&self, rc: RECT) -> Layout {
        let pad = self.s(20.0);
        let title_h = self.s(46.0);
        let mode_top = title_h + self.s(2.0);
        let mode_h = self.s(34.0);
        let mode_track = RECT {
            left: pad,
            top: mode_top,
            right: rc.right - pad,
            bottom: mode_top + mode_h,
        };
        let inset = self.s(3.0);
        let seg_w = (mode_track.right - mode_track.left - inset * 2 - self.s(4.0)) / 2;
        let focus_btn = RECT {
            left: mode_track.left + inset,
            top: mode_track.top + inset,
            right: mode_track.left + inset + seg_w,
            bottom: mode_track.bottom - inset,
        };
        let break_btn = RECT {
            left: mode_track.right - inset - seg_w,
            top: mode_track.top + inset,
            right: mode_track.right - inset,
            bottom: mode_track.bottom - inset,
        };
        let footer_h = self.s(64.0);
        let header_top = mode_track.bottom + self.s(8.0);
        let wheel_top = header_top + self.s(22.0);
        let wheel_bottom = rc.bottom - footer_h - self.s(12.0);
        let wheel_h = (wheel_bottom - wheel_top).max(self.s(120.0));
        let col_gap = self.s(18.0);
        let col_w = ((rc.right - pad * 2 - col_gap * 2) / 3).max(self.s(64.0));
        let cols = std::array::from_fn(|i| {
            let left = pad + i as i32 * (col_w + col_gap);
            RECT {
                left,
                top: wheel_top,
                right: left + col_w,
                bottom: wheel_top + wheel_h,
            }
        });
        let cy = wheel_top + wheel_h / 2;
        let band_h = self.s(40.0);
        let band = RECT {
            left: pad - self.s(4.0),
            top: cy - band_h / 2,
            right: rc.right - pad + self.s(4.0),
            bottom: cy + band_h / 2,
        };
        let btn_h = self.s(36.0);
        let btn_y = rc.bottom - footer_h + (footer_h - btn_h) / 2;
        let btn_gap = self.s(10.0);
        let btn_w = (rc.right - pad * 2 - btn_gap) / 2;
        let cancel_btn = RECT {
            left: pad,
            top: btn_y,
            right: pad + btn_w,
            bottom: btn_y + btn_h,
        };
        let ok_btn = RECT {
            left: cancel_btn.right + btn_gap,
            top: btn_y,
            right: rc.right - pad,
            bottom: btn_y + btn_h,
        };
        let close_sz = self.s(30.0);
        let close_btn = RECT {
            left: rc.right - self.s(10.0) - close_sz,
            top: self.s(8.0),
            right: rc.right - self.s(10.0),
            bottom: self.s(8.0) + close_sz,
        };
        Layout {
            title_h,
            mode_track,
            focus_btn,
            break_btn,
            header_top,
            footer_top: rc.bottom - footer_h,
            cols,
            band,
            cancel_btn,
            ok_btn,
            close_btn,
            row_h: self.s(34.0),
        }
    }
}

struct Layout {
    title_h: i32,
    mode_track: RECT,
    focus_btn: RECT,
    break_btn: RECT,
    header_top: i32,
    footer_top: i32,
    cols: [RECT; 3],
    band: RECT,
    cancel_btn: RECT,
    ok_btn: RECT,
    close_btn: RECT,
    row_h: i32,
}

fn in_rect(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn make_font(height: i32, weight: i32, face: &str) -> HFONT {
    let mut wide = [0u16; 32];
    for (i, ch) in face.encode_utf16().take(31).enumerate() {
        wide[i] = ch;
    }
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            FF_DONTCARE.0 as u32,
            PCWSTR(wide.as_ptr()),
        )
    }
}

fn draw_rr(dc: HDC, r: RECT, radius: i32, fill: COLORREF, border: Option<COLORREF>) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = match border {
            Some(c) => CreatePen(PS_SOLID, 1, c),
            None => CreatePen(PS_NULL, 0, COLORREF(0)),
        };
        let ob = SelectObject(dc, brush);
        let op = SelectObject(dc, pen);
        let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(brush);
        let _ = DeleteObject(pen);
    }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

/// Shows a phone-alarm-style 3-column (H:M:S) roller duration picker with Focus/Break mode.
/// Returns `(total_seconds, is_break)`.
#[cfg(test)]
#[test]
#[ignore = "opens the native timer dialog on the interactive desktop"]
fn timer_dismissal_reenables_without_activating_island() {
    let island = crate::IslandWindow::new(400., 160., "timer test").unwrap();
    let owner = island.hwnd();
    let probe = std::thread::spawn(move || unsafe {
        let owner = HWND(owner as *mut _);
        for _ in 0..150 {
            if let Ok(dialog) = GetWindow(owner, GW_ENABLEDPOPUP)
                && dialog != owner
                && IsWindowVisible(dialog).as_bool()
            {
                let disabled = !IsWindowEnabled(owner).as_bool();
                let _ = PostMessageW(dialog, WM_CLOSE, WPARAM(0), LPARAM(0));
                return disabled;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = PostThreadMessageW(
            GetWindowThreadProcessId(owner, None),
            WM_QUIT,
            WPARAM(0),
            LPARAM(0),
        );
        false
    });
    assert!(prompt_duration(owner, 90).is_none());
    assert!(probe.join().unwrap());
    unsafe {
        assert!(IsWindowEnabled(HWND(owner as *mut _)).as_bool());
        assert_ne!(GetForegroundWindow().0 as isize, owner);
    }
}

pub fn prompt_duration(owner: isize, default_secs: u32) -> Option<(u32, bool)> {
    register_class();
    let owner_hwnd = HWND(owner as *mut _);
    let dpi = unsafe {
        let d = if !owner_hwnd.is_invalid() {
            GetDpiForWindow(owner_hwnd)
        } else {
            96
        };
        if d == 0 { 96 } else { d }
    };
    let scale = (dpi as f32 / 96.0).clamp(1.0, 2.5);
    let s = |v: f32| (v * scale).round() as i32;
    let w = s(360.0);
    let h = s(354.0);

    let mut mon_rc = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    unsafe {
        let pt = {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            p
        };
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            mon_rc = info.rcWork;
        }
    }
    let x = mon_rc.left + (mon_rc.right - mon_rc.left - w) / 2;
    let y = mon_rc.top + (mon_rc.bottom - mon_rc.top - h) / 2;

    let secs = default_secs.clamp(1, 86_399);
    let dark = popup_theme_dark();
    let state = Box::new(State {
        values: [
            (secs / 3600) as i32,
            ((secs % 3600) / 60) as i32,
            (secs % 60) as i32,
        ],
        limits: [24, 60, 60],
        is_break: false,
        drag_col: None,
        drag_start_y: 0,
        drag_start_val: 0,
        drag_px: 0.0,
        drag_moved: false,
        hover: Hover::None,
        tracking: false,
        dark,
        glass: false,
        scale,
        font_title: make_font(s(17.0), FW_SEMIBOLD.0 as i32, "Microsoft YaHei UI"),
        font_label: make_font(s(12.0), FW_NORMAL.0 as i32, "Microsoft YaHei UI"),
        font_big: make_font(s(28.0), FW_BOLD.0 as i32, "Segoe UI"),
        font_mid: make_font(s(18.0), FW_NORMAL.0 as i32, "Segoe UI"),
        font_small: make_font(s(13.0), FW_NORMAL.0 as i32, "Segoe UI"),
        font_btn: make_font(s(14.0), FW_SEMIBOLD.0 as i32, "Microsoft YaHei UI"),
        done: false,
        result: None,
    });
    let state_ptr = Box::into_raw(state);

    let owner_was_enabled =
        !owner_hwnd.is_invalid() && unsafe { IsWindowEnabled(owner_hwnd) }.as_bool();
    if owner_was_enabled {
        let _ = unsafe { EnableWindow(owner_hwnd, false) };
    }

    // Keep the modal picker above the island even when the island is topmost.
    let ex_style = if owner_hwnd.is_invalid() {
        WS_EX_APPWINDOW
    } else {
        WS_EX_TOOLWINDOW
    };

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            CLASS_NAME,
            w!("自定义倒计时"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            owner_hwnd,
            None,
            hinst,
            Some(state_ptr.cast()),
        )
    };
    let Ok(hwnd) = hwnd else {
        if owner_was_enabled {
            let _ = unsafe { EnableWindow(owner_hwnd, true) };
        }
        unsafe { drop(Box::from_raw(state_ptr)) };
        return None;
    };

    unsafe {
        (*state_ptr).glass = crate::material::acrylic(hwnd, dark, -1);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);

        let mut msg = MSG::default();
        while !(*state_ptr).done && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Keep a valid activation target throughout teardown. The island
        // deliberately opts out of activation, unlike a normal settings panel.
        if owner_was_enabled {
            let _ = EnableWindow(owner_hwnd, true);
        }
        let _ = DestroyWindow(hwnd);
        if owner_was_enabled
            && GetWindowLongPtrW(owner_hwnd, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 == 0
        {
            let _ = SetForegroundWindow(owner_hwnd);
        }
    }

    let boxed = unsafe { Box::from_raw(state_ptr) };
    unsafe {
        for f in [
            boxed.font_title,
            boxed.font_label,
            boxed.font_big,
            boxed.font_mid,
            boxed.font_small,
            boxed.font_btn,
        ] {
            let _ = DeleteObject(f);
        }
    }
    boxed.result
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize) };
        return LRESULT(1);
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut rc) };
            paint(hdc, rc, st);
            let _ = unsafe { EndPaint(hwnd, &ps) };
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if !st.tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = unsafe { TrackMouseEvent(&mut tme) };
                st.tracking = true;
            }
            let mut rc = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut rc) };
            let lo = st.layout(rc);
            if let Some(col) = st.drag_col {
                let dy = y - st.drag_start_y;
                if dy.abs() > st.s(4.0) {
                    st.drag_moved = true;
                }
                let row_h = lo.row_h.max(1) as f32;
                let steps_f = -(dy as f32) / row_h;
                let whole = steps_f.round() as i32;
                st.values[col] = (st.drag_start_val + whole).rem_euclid(st.limits[col]);
                st.drag_px = (steps_f - whole as f32) * row_h;
                let _ = unsafe { InvalidateRect(hwnd, None, false) };
                return LRESULT(0);
            }
            let next_hover = if in_rect(lo.close_btn, x, y) {
                Hover::Close
            } else if in_rect(lo.focus_btn, x, y) {
                Hover::Focus
            } else if in_rect(lo.break_btn, x, y) {
                Hover::Break
            } else if in_rect(lo.cancel_btn, x, y) {
                Hover::Cancel
            } else if in_rect(lo.ok_btn, x, y) {
                Hover::Ok
            } else if let Some(col) = lo.cols.iter().position(|r| in_rect(*r, x, y)) {
                Hover::Col(col)
            } else {
                Hover::None
            };
            if next_hover != st.hover {
                st.hover = next_hover;
                let _ = unsafe { InvalidateRect(hwnd, None, false) };
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            st.tracking = false;
            if st.hover != Hover::None {
                st.hover = Hover::None;
                let _ = unsafe { InvalidateRect(hwnd, None, false) };
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = (wparam.0 >> 16) as i16 as i32;
            let mut pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
            let mut rc = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut rc) };
            let lo = st.layout(rc);
            let col = lo
                .cols
                .iter()
                .position(|r| in_rect(*r, pt.x, pt.y))
                .or(match st.hover {
                    Hover::Col(c) => Some(c),
                    _ => None,
                });
            if let Some(col) = col {
                let step = if delta > 0 { -1 } else { 1 };
                st.step_col(col, step);
                let _ = unsafe { InvalidateRect(hwnd, None, false) };
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut rc) };
            let lo = st.layout(rc);
            if in_rect(lo.close_btn, x, y) || in_rect(lo.cancel_btn, x, y) {
                st.result = None;
                st.done = true;
                return LRESULT(0);
            }
            if in_rect(lo.focus_btn, x, y) {
                if st.is_break {
                    st.is_break = false;
                    let _ = unsafe { InvalidateRect(hwnd, None, false) };
                }
                return LRESULT(0);
            }
            if in_rect(lo.break_btn, x, y) {
                if !st.is_break {
                    st.is_break = true;
                    let _ = unsafe { InvalidateRect(hwnd, None, false) };
                }
                return LRESULT(0);
            }
            if in_rect(lo.ok_btn, x, y) {
                let total = st.total_seconds();
                if total > 0 {
                    st.result = Some((total, st.is_break));
                    st.done = true;
                }
                return LRESULT(0);
            }
            if let Some(col) = lo.cols.iter().position(|r| in_rect(*r, x, y)) {
                st.drag_col = Some(col);
                st.drag_start_y = y;
                st.drag_start_val = st.values[col];
                st.drag_px = 0.0;
                st.drag_moved = false;
                unsafe { SetCapture(hwnd) };
                return LRESULT(0);
            }
            if y < lo.title_h {
                let _ = unsafe { ReleaseCapture() };
                let _ = unsafe {
                    SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION as usize),
                        LPARAM(0),
                    )
                };
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(col) = st.drag_col.take() {
                let _ = unsafe { ReleaseCapture() };
                if !st.drag_moved {
                    let mut rc = RECT::default();
                    let _ = unsafe { GetClientRect(hwnd, &mut rc) };
                    let lo = st.layout(rc);
                    let cy = (lo.cols[col].top + lo.cols[col].bottom) / 2;
                    if y < cy - lo.row_h / 2 {
                        st.step_col(col, -1);
                    } else if y > cy + lo.row_h / 2 {
                        st.step_col(col, 1);
                    }
                }
                st.drag_px = 0.0;
                st.drag_moved = false;
                let _ = unsafe { InvalidateRect(hwnd, None, false) };
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                st.result = None;
                st.done = true;
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                let total = st.total_seconds();
                if total > 0 {
                    st.result = Some((total, st.is_break));
                    st.done = true;
                }
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            st.result = None;
            st.done = true;
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint(hdc: HDC, rc: RECT, st: &State) {
    let (
        bg,
        footer_bg,
        band_bg,
        border,
        text,
        muted,
        faint,
        btn_bg,
        btn_hov,
        primary,
        primary_hov,
        primary_fg,
    ) = if st.dark {
        (
            rgb(36, 40, 47),
            rgb(30, 32, 37),
            rgb(54, 59, 68),
            rgb(70, 74, 82),
            rgb(246, 248, 250),
            rgb(156, 162, 174),
            rgb(96, 102, 114),
            rgb(52, 56, 62),
            rgb(66, 70, 78),
            rgb(96, 205, 255),
            rgb(82, 188, 238),
            rgb(18, 28, 34),
        )
    } else {
        (
            rgb(248, 250, 253),
            rgb(239, 242, 247),
            rgb(230, 235, 244),
            rgb(212, 217, 224),
            rgb(24, 28, 34),
            rgb(100, 108, 120),
            rgb(168, 174, 184),
            rgb(255, 255, 255),
            rgb(244, 246, 250),
            rgb(0, 103, 192),
            rgb(20, 116, 198),
            rgb(255, 255, 255),
        )
    };
    let lo = st.layout(rc);
    let glass_h = if st.glass { rc.bottom } else { 0 };
    crate::material::paint_popup(hdc, rc, bg, glass_h, |dc| unsafe {
        SetBkMode(dc, TRANSPARENT);
        // Title
        let mut tr = RECT {
            left: st.s(20.0),
            top: st.s(12.0),
            right: lo.close_btn.left - st.s(8.0),
            bottom: lo.title_h,
        };
        SelectObject(dc, st.font_title);
        SetTextColor(dc, text);
        let mut title_w: Vec<u16> = "自定义倒计时".encode_utf16().collect();
        DrawTextW(
            dc,
            &mut title_w,
            &mut tr,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        // Close button
        if st.hover == Hover::Close {
            draw_rr(dc, lo.close_btn, st.s(6.0), rgb(196, 43, 28), None);
            SetTextColor(dc, rgb(255, 255, 255));
        } else {
            SetTextColor(dc, muted);
        }
        let mut close_r = lo.close_btn;
        let mut x_w: Vec<u16> = "×".encode_utf16().collect();
        DrawTextW(
            dc,
            &mut x_w,
            &mut close_r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        // Focus / Break segmented mode selector
        draw_rr(dc, lo.mode_track, st.s(9.0), footer_bg, Some(border));
        let focus_active = !st.is_break;
        let break_active = st.is_break;
        let focus_fill = if focus_active {
            if st.dark {
                rgb(78, 58, 30)
            } else {
                rgb(255, 240, 214)
            }
        } else if st.hover == Hover::Focus {
            btn_hov
        } else {
            footer_bg
        };
        let focus_border = focus_active.then_some(rgb(255, 159, 10));
        if focus_active || st.hover == Hover::Focus {
            draw_rr(dc, lo.focus_btn, st.s(7.0), focus_fill, focus_border);
        }
        let break_fill = if break_active {
            if st.dark {
                rgb(28, 68, 42)
            } else {
                rgb(218, 246, 226)
            }
        } else if st.hover == Hover::Break {
            btn_hov
        } else {
            footer_bg
        };
        let break_border = break_active.then_some(rgb(48, 209, 88));
        if break_active || st.hover == Hover::Break {
            draw_rr(dc, lo.break_btn, st.s(7.0), break_fill, break_border);
        }
        SelectObject(dc, st.font_btn);
        SetTextColor(
            dc,
            if focus_active {
                if st.dark {
                    rgb(255, 198, 105)
                } else {
                    rgb(178, 96, 0)
                }
            } else {
                muted
            },
        );
        let mut fr = lo.focus_btn;
        let mut fw: Vec<u16> = "专注模式".encode_utf16().collect();
        DrawTextW(dc, &mut fw, &mut fr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        SetTextColor(
            dc,
            if break_active {
                if st.dark {
                    rgb(118, 236, 146)
                } else {
                    rgb(18, 130, 52)
                }
            } else {
                muted
            },
        );
        let mut br = lo.break_btn;
        let mut bw: Vec<u16> = "休息模式".encode_utf16().collect();
        DrawTextW(dc, &mut bw, &mut br, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        // Column headers (时 / 分 / 秒)
        SelectObject(dc, st.font_label);
        SetTextColor(dc, muted);
        for (i, label) in ["时", "分", "秒"].iter().enumerate() {
            let mut hr = RECT {
                left: lo.cols[i].left,
                top: lo.header_top,
                right: lo.cols[i].right,
                bottom: lo.cols[i].top - st.s(2.0),
            };
            let mut lw: Vec<u16> = label.encode_utf16().collect();
            DrawTextW(dc, &mut lw, &mut hr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }

        // Center selection band across all 3 columns
        draw_rr(dc, lo.band, st.s(10.0), band_bg, Some(border));

        // 3 Roller columns
        for col in 0..3 {
            let r = lo.cols[col];
            let cy = (r.top + r.bottom) / 2;
            let offset_px = if st.drag_col == Some(col) {
                st.drag_px.round() as i32
            } else {
                0
            };
            let saved = SaveDC(dc);
            IntersectClipRect(dc, r.left, r.top, r.right, r.bottom);
            for step in -2..=2 {
                let val = (st.values[col] + step).rem_euclid(st.limits[col]);
                let y_mid = cy + step * lo.row_h - offset_px;
                let (font, col_rgb) = match step.abs() {
                    0 => (st.font_big, text),
                    1 => (st.font_mid, muted),
                    _ => (st.font_small, faint),
                };
                SelectObject(dc, font);
                SetTextColor(dc, col_rgb);
                let mut cell = RECT {
                    left: r.left,
                    top: y_mid - lo.row_h / 2,
                    right: r.right,
                    bottom: y_mid + lo.row_h / 2,
                };
                let mut num: Vec<u16> = format!("{val:02}").encode_utf16().collect();
                DrawTextW(
                    dc,
                    &mut num,
                    &mut cell,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }
            let _ = RestoreDC(dc, saved);
        }

        // Colons between H : M : S
        SelectObject(dc, st.font_big);
        SetTextColor(dc, muted);
        for i in 0..2 {
            let mut cr = RECT {
                left: lo.cols[i].right,
                top: lo.band.top,
                right: lo.cols[i + 1].left,
                bottom: lo.band.bottom,
            };
            let mut colon: Vec<u16> = ":".encode_utf16().collect();
            DrawTextW(
                dc,
                &mut colon,
                &mut cr,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        // Footer bar
        let footer_rc = RECT {
            left: 0,
            top: lo.footer_top,
            right: rc.right,
            bottom: rc.bottom,
        };
        crate::material::fill(dc, footer_rc, footer_bg);
        let pen = CreatePen(PS_SOLID, 1, border);
        let op = SelectObject(dc, pen);
        let _ = MoveToEx(dc, 0, lo.footer_top, None);
        let _ = LineTo(dc, rc.right, lo.footer_top);
        SelectObject(dc, op);
        let _ = DeleteObject(pen);

        // Cancel button
        let c_bg = if st.hover == Hover::Cancel {
            btn_hov
        } else {
            btn_bg
        };
        draw_rr(dc, lo.cancel_btn, st.s(6.0), c_bg, Some(border));
        SelectObject(dc, st.font_btn);
        SetTextColor(dc, text);
        let mut cr = lo.cancel_btn;
        let mut cw: Vec<u16> = "取消".encode_utf16().collect();
        DrawTextW(dc, &mut cw, &mut cr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        // OK button
        let valid = st.total_seconds() > 0;
        let (mode_primary, mode_primary_hov) = if st.is_break {
            if st.dark {
                (rgb(48, 209, 88), rgb(40, 190, 78))
            } else {
                (rgb(26, 152, 64), rgb(22, 136, 56))
            }
        } else {
            (primary, primary_hov)
        };
        let o_bg = if !valid {
            btn_bg
        } else if st.hover == Hover::Ok {
            mode_primary_hov
        } else {
            mode_primary
        };
        draw_rr(dc, lo.ok_btn, st.s(6.0), o_bg, (!valid).then_some(border));
        SetTextColor(dc, if valid { primary_fg } else { muted });
        let mut or = lo.ok_btn;
        let mut ow: Vec<u16> = if st.is_break {
            "开始休息"
        } else {
            "开始专注"
        }
        .encode_utf16()
        .collect();
        DrawTextW(dc, &mut ow, &mut or, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    });
}
