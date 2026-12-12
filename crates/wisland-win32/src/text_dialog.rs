use std::mem::size_of;
use std::sync::Once;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, RPC_E_CHANGED_MODE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::popup_theme_dark;

const EDIT_ID: i32 = 100;
const EM_SETSEL: u32 = 0x00B1;
const MAX_TEXT: usize = 100_000;
const DIALOG_CLASS: PCWSTR = w!("WislandTextDialog");

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    Close,
    Cancel,
    Ok,
}

struct DialogPalette {
    bg: COLORREF,
    surface: COLORREF,
    border: COLORREF,
    input_border: COLORREF,
    text: COLORREF,
    text_muted: COLORREF,
    btn_secondary: COLORREF,
    btn_secondary_hover: COLORREF,
    btn_primary: COLORREF,
    btn_primary_hover: COLORREF,
    btn_primary_fg: COLORREF,
    close_hover: COLORREF,
}

impl DialogPalette {
    fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                bg: rgb(28, 30, 38),
                surface: rgb(22, 24, 31),
                border: rgb(56, 62, 78),
                input_border: rgb(64, 71, 89),
                text: rgb(244, 246, 250),
                text_muted: rgb(156, 163, 178),
                btn_secondary: rgb(42, 46, 58),
                btn_secondary_hover: rgb(54, 60, 76),
                btn_primary: rgb(59, 130, 246),
                btn_primary_hover: rgb(79, 146, 252),
                btn_primary_fg: rgb(255, 255, 255),
                close_hover: rgb(54, 58, 72),
            }
        } else {
            Self {
                bg: rgb(247, 248, 252),
                surface: rgb(255, 255, 255),
                border: rgb(214, 220, 232),
                input_border: rgb(202, 210, 226),
                text: rgb(22, 24, 32),
                text_muted: rgb(104, 112, 128),
                btn_secondary: rgb(232, 236, 244),
                btn_secondary_hover: rgb(220, 226, 238),
                btn_primary: rgb(47, 111, 224),
                btn_primary_hover: rgb(62, 126, 238),
                btn_primary_fg: rgb(255, 255, 255),
                close_hover: rgb(230, 234, 242),
            }
        }
    }
}

struct DialogState {
    title: String,
    initial: Vec<u16>,
    result_text: Option<String>,
    multiline: bool,
    readonly: bool,
    password: bool,
    dark: bool,
    dpi_scale: f32,
    edit_hwnd: HWND,
    title_font: HFONT,
    body_font: HFONT,
    btn_font: HFONT,
    edit_bg_brush: HBRUSH,
    hover: HoverTarget,
    done: bool,
    accepted: bool,
    close_rect: RECT,
    input_frame: RECT,
    cancel_rect: RECT,
    ok_rect: RECT,
    header_h: i32,
}

impl Drop for DialogState {
    fn drop(&mut self) {
        unsafe {
            if !self.title_font.is_invalid() {
                let _ = DeleteObject(self.title_font);
            }
            if !self.body_font.is_invalid() {
                let _ = DeleteObject(self.body_font);
            }
            if !self.btn_font.is_invalid() {
                let _ = DeleteObject(self.btn_font);
            }
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush);
            }
        }
    }
}

pub fn prompt_text(owner: isize, title: &str, initial: &str, multiline: bool) -> Option<String> {
    text_dialog(owner, title, initial, multiline, false, false)
}

pub fn prompt_secret(owner: isize, title: &str) -> Option<String> {
    text_dialog(owner, title, "", false, true, false)
}

pub fn view_text(owner: isize, title: &str, text: &str) {
    let _ = text_dialog(owner, title, text, true, false, true);
}

pub fn pick_open_file(owner: isize, title: &str) -> Option<String> {
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init.is_err() && init != RPC_E_CHANGED_MODE {
            return None;
        }
        let _apartment = Apartment(init.is_ok());
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide_title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let _ = dialog.SetTitle(PCWSTR(wide_title.as_ptr()));
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
        dialog.Show(HWND(owner as *mut _)).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

fn ensure_dialog_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(dialog_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: DIALOG_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

fn create_ui_font(px: i32, weight: i32) -> HFONT {
    unsafe {
        let mut lf = LOGFONTW {
            lfHeight: -px,
            lfWeight: weight,
            lfQuality: CLEARTYPE_QUALITY,
            ..Default::default()
        };
        let name: Vec<u16> = "Microsoft YaHei UI".encode_utf16().collect();
        let n = name.len().min(lf.lfFaceName.len() - 1);
        lf.lfFaceName[..n].copy_from_slice(&name[..n]);
        CreateFontIndirectW(&lf)
    }
}

fn pt_in_rect(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn compute_center_pos(owner: HWND, w: i32, h: i32) -> (i32, i32) {
    unsafe {
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let mut cx = (work.left + work.right) / 2;
        let mut cy = (work.top + work.bottom) / 2;
        if !owner.is_invalid() {
            let mut r = RECT::default();
            if GetWindowRect(owner, &mut r).is_ok() && (r.right - r.left) >= 240 && (r.bottom - r.top) >= 180 {
                cx = (r.left + r.right) / 2;
                cy = (r.top + r.bottom) / 2;
            }
        }
        let x = (cx - w / 2).clamp(work.left + 12, (work.right - w - 12).max(work.left + 12));
        let y = (cy - h / 2).clamp(work.top + 12, (work.bottom - h - 12).max(work.top + 12));
        (x, y)
    }
}

fn text_dialog(
    owner: isize,
    title: &str,
    initial: &str,
    multiline: bool,
    password: bool,
    readonly: bool,
) -> Option<String> {
    ensure_dialog_class();
    let owner_hwnd = HWND(owner as *mut _);
    let dpi = unsafe {
        if !owner_hwnd.is_invalid() {
            GetDpiForWindow(owner_hwnd)
        } else {
            96
        }
    };
    let scale = (dpi as f32 / 96.0).clamp(1.0, 2.5);
    let s = |v: f32| (v * scale).round() as i32;

    let win_w = s(if multiline { 480.0 } else { 420.0 });
    let win_h = s(if multiline { 336.0 } else { 164.0 });
    let (x, y) = compute_center_pos(owner_hwnd, win_w, win_h);

    let dark = popup_theme_dark();
    let pal = DialogPalette::for_theme(dark);

    let header_h = s(44.0);
    let pad = s(18.0);
    let btn_h = s(32.0);
    let btn_w = s(78.0);
    let btn_gap = s(10.0);
    let footer_y = win_h - pad - btn_h;

    let close_sz = s(28.0);
    let close_rect = RECT {
        left: win_w - s(12.0) - close_sz,
        top: (header_h - close_sz) / 2,
        right: win_w - s(12.0),
        bottom: (header_h + close_sz) / 2,
    };
    let input_frame = RECT {
        left: pad,
        top: header_h + s(4.0),
        right: win_w - pad,
        bottom: footer_y - s(14.0),
    };
    let ok_rect = RECT {
        left: win_w - pad - btn_w,
        top: footer_y,
        right: win_w - pad,
        bottom: footer_y + btn_h,
    };
    let cancel_rect = RECT {
        left: ok_rect.left - btn_gap - btn_w,
        top: footer_y,
        right: ok_rect.left - btn_gap,
        bottom: footer_y + btn_h,
    };

    let mut state = Box::new(DialogState {
        title: title.to_string(),
        initial: initial.encode_utf16().take(MAX_TEXT).chain([0]).collect(),
        result_text: None,
        multiline,
        readonly,
        password,
        dark,
        dpi_scale: scale,
        edit_hwnd: HWND::default(),
        title_font: create_ui_font(s(14.0), FW_SEMIBOLD.0 as i32),
        body_font: create_ui_font(s(13.5), FW_NORMAL.0 as i32),
        btn_font: create_ui_font(s(12.5), FW_MEDIUM.0 as i32),
        edit_bg_brush: unsafe { CreateSolidBrush(pal.surface) },
        hover: HoverTarget::None,
        done: false,
        accepted: false,
        close_rect,
        input_frame,
        cancel_rect,
        ok_rect,
        header_h,
    });

    let title_w: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let hinst = unsafe { GetModuleHandleW(None) }.ok()?;
    let state_ptr = (&mut *state as *mut DialogState) as *const std::ffi::c_void;

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            DIALOG_CLASS,
            PCWSTR(title_w.as_ptr()),
            WS_POPUP | WS_CLIPCHILDREN | WS_VISIBLE,
            x,
            y,
            win_w,
            win_h,
            owner_hwnd,
            None,
            hinst,
            Some(state_ptr),
        )
        .ok()?
    };

    unsafe {
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let border_col = pal.border.0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&border_col as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        let _ = SetForegroundWindow(hwnd);
        if !state.edit_hwnd.is_invalid() {
            let _ = SetFocus(state.edit_hwnd);
            if !readonly {
                SendMessageW(state.edit_hwnd, EM_SETSEL, WPARAM(0), LPARAM(-1));
            }
        }
    }

    let mut msg = MSG::default();
    unsafe {
        while !state.done {
            let ret = GetMessageW(&mut msg, None, 0, 0).0;
            if ret <= 0 {
                break;
            }
            if msg.message == WM_KEYDOWN {
                let vk = msg.wParam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    state.done = true;
                    state.accepted = false;
                    break;
                }
                if vk == VK_RETURN.0 {
                    let ctrl_down = (GetKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0;
                    if !state.multiline || ctrl_down || state.readonly {
                        accept_dialog(hwnd, &mut state);
                        break;
                    }
                }
                if vk == b'A' as u16 {
                    let ctrl_down = (GetKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0;
                    if ctrl_down && !state.edit_hwnd.is_invalid() {
                        SendMessageW(state.edit_hwnd, EM_SETSEL, WPARAM(0), LPARAM(-1));
                        continue;
                    }
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
    }

    if state.accepted {
        state.result_text.take()
    } else {
        None
    }
}

fn accept_dialog(hwnd: HWND, state: &mut DialogState) {
    unsafe {
        let mut buf = vec![0u16; MAX_TEXT + 1];
        let len = GetDlgItemTextW(hwnd, EDIT_ID, &mut buf);
        buf.truncate(len as usize);
        state.result_text = Some(String::from_utf16_lossy(&buf));
        state.accepted = true;
        state.done = true;
    }
}

fn fill_round_rect(hdc: HDC, r: RECT, rad: i32, fill: COLORREF, stroke: Option<COLORREF>) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = match stroke {
            Some(c) => CreatePen(PS_SOLID, 1, c),
            None => CreatePen(PS_NULL, 0, COLORREF(0)),
        };
        let old_b = SelectObject(hdc, brush);
        let old_p = SelectObject(hdc, pen);
        let _ = RoundRect(hdc, r.left, r.top, r.right, r.bottom, rad * 2, rad * 2);
        SelectObject(hdc, old_b);
        SelectObject(hdc, old_p);
        let _ = DeleteObject(brush);
        let _ = DeleteObject(pen);
    }
}

fn draw_centered_text(hdc: HDC, r: RECT, text: &str, font: HFONT, color: COLORREF, left_align: bool) {
    unsafe {
        let old_f = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, color);
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = r;
        let flags = if left_align {
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS
        } else {
            DT_CENTER | DT_VCENTER | DT_SINGLELINE
        };
        DrawTextW(hdc, &mut wide, &mut rect, flags);
        SelectObject(hdc, old_f);
    }
}

unsafe extern "system" fn dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let state = &mut *ptr;
        let pal = DialogPalette::for_theme(state.dark);
        let s = |v: f32| (v * state.dpi_scale).round() as i32;

        match msg {
            WM_CREATE => {
                let inset_x = s(10.0);
                let inset_y = if state.multiline { s(8.0) } else { s(11.0) };
                let mut edit_style = (WS_CHILD | WS_VISIBLE | WS_TABSTOP).0;
                if state.multiline {
                    edit_style |= (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0;
                } else {
                    edit_style |= ES_AUTOHSCROLL as u32;
                }
                if state.password {
                    edit_style |= ES_PASSWORD as u32;
                }
                if state.readonly {
                    edit_style |= ES_READONLY as u32;
                }
                let hinst = GetModuleHandleW(None).unwrap_or_default();
                let ex = state.input_frame.left + inset_x;
                let ey = state.input_frame.top + inset_y;
                let ew = (state.input_frame.right - state.input_frame.left - inset_x * 2).max(20);
                let eh = (state.input_frame.bottom - state.input_frame.top - inset_y * 2).max(18);
                if let Ok(edit) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    PCWSTR(state.initial.as_ptr()),
                    WINDOW_STYLE(edit_style),
                    ex,
                    ey,
                    ew,
                    eh,
                    hwnd,
                    HMENU(EDIT_ID as *mut _),
                    hinst,
                    None,
                ) {
                    state.edit_hwnd = edit;
                    SendMessageW(edit, WM_SETFONT, WPARAM(state.body_font.0 as usize), LPARAM(1));
                    const EM_SETLIMITTEXT: u32 = 0x00C5;
                    SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(MAX_TEXT), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let hdc = HDC(wp.0 as *mut _);
                SetTextColor(hdc, pal.text);
                SetBkColor(hdc, pal.surface);
                LRESULT(state.edit_bg_brush.0 as isize)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let bg_brush = CreateSolidBrush(pal.bg);
                FillRect(hdc, &rc, bg_brush);
                let _ = DeleteObject(bg_brush);

                // Title
                let title_r = RECT {
                    left: s(18.0),
                    top: 0,
                    right: state.close_rect.left - s(8.0),
                    bottom: state.header_h,
                };
                draw_centered_text(hdc, title_r, &state.title, state.title_font, pal.text, true);

                // Close button
                if state.hover == HoverTarget::Close {
                    fill_round_rect(hdc, state.close_rect, s(8.0), pal.close_hover, None);
                }
                draw_centered_text(
                    hdc,
                    state.close_rect,
                    "×",
                    state.title_font,
                    if state.hover == HoverTarget::Close {
                        pal.text
                    } else {
                        pal.text_muted
                    },
                    false,
                );

                // Input rounded surface container
                fill_round_rect(
                    hdc,
                    state.input_frame,
                    s(10.0),
                    pal.surface,
                    Some(pal.input_border),
                );

                // Footer buttons
                if !state.readonly {
                    let cancel_bg = if state.hover == HoverTarget::Cancel {
                        pal.btn_secondary_hover
                    } else {
                        pal.btn_secondary
                    };
                    fill_round_rect(hdc, state.cancel_rect, s(9.0), cancel_bg, None);
                    draw_centered_text(hdc, state.cancel_rect, "取消", state.btn_font, pal.text, false);
                }
                let ok_bg = if state.hover == HoverTarget::Ok {
                    pal.btn_primary_hover
                } else {
                    pal.btn_primary
                };
                fill_round_rect(hdc, state.ok_rect, s(9.0), ok_bg, None);
                draw_centered_text(
                    hdc,
                    state.ok_rect,
                    if state.readonly { "关闭" } else { "确定" },
                    state.btn_font,
                    pal.btn_primary_fg,
                    false,
                );

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                let next = if pt_in_rect(state.close_rect, x, y) {
                    HoverTarget::Close
                } else if !state.readonly && pt_in_rect(state.cancel_rect, x, y) {
                    HoverTarget::Cancel
                } else if pt_in_rect(state.ok_rect, x, y) {
                    HoverTarget::Ok
                } else {
                    HoverTarget::None
                };
                if next != state.hover {
                    state.hover = next;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                if pt_in_rect(state.close_rect, x, y)
                    || (!state.readonly && pt_in_rect(state.cancel_rect, x, y))
                {
                    state.done = true;
                    state.accepted = false;
                } else if pt_in_rect(state.ok_rect, x, y) {
                    accept_dialog(hwnd, state);
                } else if y < state.header_h {
                    let _ = ReleaseCapture();
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_COMMAND if wp.0 as u16 == IDOK.0 as u16 => {
                accept_dialog(hwnd, state);
                LRESULT(0)
            }
            WM_COMMAND if wp.0 as u16 == IDCANCEL.0 as u16 => {
                state.done = true;
                state.accepted = false;
                LRESULT(0)
            }
            WM_CLOSE => {
                state.done = true;
                state.accepted = false;
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn native_multiline_dialog_returns_unicode_text() {
        let owner = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let helper = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(hwnd) =
                    unsafe { FindWindowW(DIALOG_CLASS, w!("Wisland 文本输入测试")) }
                {
                    return unsafe {
                        SendMessageW(hwnd, WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(0));
                        true
                    };
                }
                if Instant::now() >= deadline {
                    let _ = unsafe { PostThreadMessageW(owner, WM_QUIT, WPARAM(0), LPARAM(0)) };
                    return false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let result = prompt_text(0, "Wisland 文本输入测试", "第一行\r\n第二行", true);
        assert_eq!(result.as_deref(), Some("第一行\r\n第二行"));
        assert!(helper.join().unwrap());
    }
}
