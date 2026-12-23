mod paint;
use std::sync::Once;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{SetWindowTheme, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL,
    VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::dialog::{
    DialogPalette, DialogResources, EM_SETSEL, ModalWindow, draw_centered_text, fill_round_rect,
    owner_scale, pt_in_rect, register_class,
};
use crate::popup_theme_dark;

const EDIT_ID: i32 = 100;
const MAX_TEXT: usize = 100_000;
const DIALOG_CLASS: PCWSTR = w!("WislandTextDialog");

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    Close,
    Cancel,
    Ok,
}

struct DialogState {
    title: String,
    hint: String,
    glass: bool,
    initial: Vec<u16>,
    fields: Vec<(String, String)>,
    results: Vec<String>,
    mode: Mode,
    dark: bool,
    dpi_scale: f32,
    edit_hwnd: HWND,
    resources: DialogResources,
    hover: HoverTarget,
    done: bool,
    accepted: bool,
    close_rect: RECT,
    input_frame: RECT,
    cancel_rect: RECT,
    ok_rect: RECT,
    header_h: i32,
}

impl DialogState {
    fn field_rect(&self, index: usize) -> RECT {
        let mut frame = self.input_frame;
        if !self.fields.is_empty() {
            let s = |n: f32| (n * self.dpi_scale).round() as i32;
            frame.left += s(166.);
            frame.top += s(46. * index as f32);
            frame.bottom = frame.top + s(36.);
        }
        frame
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Text,
    Multiline,
    Secret,
    View,
    Confirm,
}

impl Mode {
    fn multiline(self) -> bool {
        matches!(self, Self::Multiline | Self::View | Self::Confirm)
    }

    fn accepts_enter(self, ctrl: bool) -> bool {
        ctrl || !matches!(self, Self::Multiline | Self::Confirm)
    }
}

pub fn prompt_fields(
    owner: isize,
    title: &str,
    hint: &str,
    fields: &[(&str, &str)],
) -> Option<Vec<String>> {
    if !(1..=6).contains(&fields.len()) {
        return None;
    }
    show_dialog(owner, title, "", Mode::Text, hint, fields, None)
}

pub fn prompt_text(owner: isize, title: &str, initial: &str, multiline: bool) -> Option<String> {
    let (mode, hint) = if multiline {
        (Mode::Multiline, "按 Enter 换行，按 Ctrl + Enter 确定。")
    } else {
        (Mode::Text, "")
    };
    show_dialog(owner, title, initial, mode, hint, &[], None)?.pop()
}

pub fn prompt_list(owner: isize, title: &str, initial: &str) -> Option<String> {
    show_dialog(
        owner,
        title,
        initial,
        Mode::Multiline,
        "每行一项，按 Ctrl + Enter 确定。",
        &[],
        None,
    )?
    .pop()
}

pub fn prompt_secret(owner: isize, title: &str) -> Option<String> {
    show_dialog(
        owner,
        title,
        "",
        Mode::Secret,
        "留空并确定将清除已保存的值。",
        &[],
        None,
    )?
    .pop()
}

pub fn view_text(owner: isize, title: &str, text: &str) {
    view_text_until(owner, title, text, None);
}

pub fn view_text_until(
    owner: isize,
    title: &str,
    text: &str,
    deadline: Option<std::time::Instant>,
) {
    let _ = show_dialog(owner, title, text, Mode::View, "", &[], deadline);
}

pub fn confirm_choice(owner: isize, title: &str, detail: &str) -> bool {
    show_dialog(
        owner,
        title,
        detail,
        Mode::Confirm,
        "按 Ctrl + Enter 确定，按 Esc 取消。",
        &[],
        None,
    )
    .is_some()
}

fn ensure_dialog_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| register_class(DIALOG_CLASS, Some(dialog_wnd_proc)));
}

fn show_dialog(
    owner: isize,
    title: &str,
    initial: &str,
    mode: Mode,
    hint: &str,
    fields: &[(&str, &str)],
    deadline: Option<std::time::Instant>,
) -> Option<Vec<String>> {
    let multiline = mode.multiline();
    let readonly = mode == Mode::View;
    let confirm_mode = mode == Mode::Confirm;
    ensure_dialog_class();
    let owner_hwnd = HWND(owner as *mut _);
    let scale = owner_scale(owner_hwnd);
    let s = |v: f32| (v * scale).round() as i32;

    let header_h = s(52.0);
    let pad = s(22.0);
    let input_top = header_h + if hint.is_empty() { 0 } else { s(22.0) };
    let input_h = if confirm_mode {
        let lines = initial.lines().count().clamp(3, 9) as f32;
        s(24.0 + lines * 21.0)
    } else {
        s(if multiline {
            210.0
        } else {
            36.0 + 46.0 * fields.len().saturating_sub(1) as f32
        })
    };
    let win_w = s(if multiline || !fields.is_empty() {
        520.0
    } else {
        420.0
    });
    let win_h = input_top + input_h + s(78.0);

    let dark = popup_theme_dark();
    let pal = DialogPalette::for_theme(dark);
    let btn_h = s(32.0);
    let btn_gap = s(10.0);
    let btn_w = s(86.0);
    let footer_y = win_h - s(16.0) - btn_h;

    let close_sz = s(28.0);
    let close_rect = RECT {
        left: win_w - s(16.0) - close_sz,
        top: (header_h - close_sz) / 2,
        right: win_w - s(16.0),
        bottom: (header_h + close_sz) / 2,
    };
    let input_frame = RECT {
        left: pad,
        top: input_top,
        right: win_w - pad,
        bottom: input_top + input_h,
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

    let initial = if multiline {
        initial.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        initial.to_owned()
    };
    let initial: Vec<_> = initial.encode_utf16().chain([0]).collect();
    // Never accept a truncated ledger or a partially displayed confirmation.
    if initial.len() > MAX_TEXT + 1 && !readonly {
        return None;
    }
    let mut state = Box::new(DialogState {
        title: title.to_string(),
        hint: hint.to_string(),
        glass: false,
        initial,
        fields: fields
            .iter()
            .map(|(label, value)| (label.to_string(), value.to_string()))
            .collect(),
        results: Vec::new(),
        mode,
        dark,
        dpi_scale: scale,
        edit_hwnd: HWND::default(),
        resources: DialogResources::new(scale, &pal),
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
    // The boxed state precedes the guard and stays at a stable address through DestroyWindow.
    let window = unsafe {
        ModalWindow::create(
            owner_hwnd,
            DIALOG_CLASS,
            PCWSTR(title_w.as_ptr()),
            (win_w, win_h),
            std::ptr::from_mut(&mut *state).cast(),
            deadline,
        )?
    };
    let hwnd = window.hwnd;
    unsafe {
        state.glass = crate::material::acrylic(hwnd, dark, input_top);
        window.show();
        if !state.edit_hwnd.is_invalid() {
            let _ = SetFocus(state.edit_hwnd);
            if !readonly && !multiline {
                SendMessageW(state.edit_hwnd, EM_SETSEL, WPARAM(0), LPARAM(-1));
            } else if !readonly && !confirm_mode {
                let len = state.initial.len().saturating_sub(1);
                SendMessageW(
                    state.edit_hwnd,
                    EM_SETSEL,
                    WPARAM(len),
                    LPARAM(len as isize),
                );
            }
        }
    }

    unsafe {
        while !state.done {
            let Some(msg) = window.next(!state.fields.is_empty()) else {
                break;
            };
            if msg.message == WM_KEYDOWN {
                let vk = msg.wParam.0 as u16;
                if vk == VK_RETURN.0 {
                    let ctrl_down = (GetKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0;
                    if state.mode == Mode::Confirm && !ctrl_down {
                        continue;
                    }
                    if mode.accepts_enter(ctrl_down) {
                        accept_dialog(hwnd, &mut state);
                        break;
                    }
                }
                if vk == b'A' as u16 {
                    let ctrl_down = (GetKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0;
                    if ctrl_down && !state.edit_hwnd.is_invalid() {
                        SendMessageW(msg.hwnd, EM_SETSEL, WPARAM(0), LPARAM(-1));
                        continue;
                    }
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(window);

    if state.accepted {
        Some(std::mem::take(&mut state.results))
    } else {
        None
    }
}

fn accept_dialog(hwnd: HWND, state: &mut DialogState) {
    unsafe {
        if state.mode != Mode::Confirm {
            let mut buf = vec![0u16; MAX_TEXT + 1];
            for i in 0..state.fields.len().max(1) {
                let len = GetDlgItemTextW(hwnd, EDIT_ID + i as i32, &mut buf);
                state
                    .results
                    .push(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
        state.accepted = true;
        state.done = true;
    }
}

#[cfg(test)]
#[test]
#[ignore = "opens a native text dialog on the interactive desktop"]
fn city_prompt_accepts_input_above_a_topmost_island() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, VK_ESCAPE};
    let _guard = crate::NATIVE_WINDOW_TEST
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use std::time::{Duration, Instant};
    let island = crate::IslandWindow::new(640., 380., "Test island").unwrap();
    island.set_keep_on_top(true);
    island.show();
    let owner = island.hwnd();
    let probe = std::thread::spawn(move || unsafe {
        let hwnd = HWND(owner as *mut _);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            if let Ok(dialog) = GetWindow(hwnd, GW_ENABLEDPOPUP)
                && dialog != hwnd
                && IsWindowVisible(dialog).as_bool()
                && let Ok(edit) = GetDlgItem(dialog, EDIT_ID)
            {
                let above =
                    crate::system::is_above(dialog, hwnd) && !IsWindowEnabled(hwnd).as_bool();
                for ch in "杭州".encode_utf16() {
                    PostMessageW(edit, WM_CHAR, WPARAM(ch as usize), LPARAM(1)).unwrap();
                }
                PostMessageW(edit, WM_KEYDOWN, WPARAM(VK_RETURN.0 as usize), LPARAM(1)).unwrap();
                return above;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = PostMessageW(hwnd, WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(1));
        false
    });
    let result = prompt_text(owner, "添加城市", "", false);
    assert!(probe.join().unwrap());
    assert_eq!(result.as_deref(), Some("杭州"));
    assert!(unsafe { IsWindowEnabled(HWND(owner as *mut _)).as_bool() });
}

unsafe extern "system" fn dialog_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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
        if msg == WM_COMMAND && (EDIT_ID..EDIT_ID + 6).contains(&(wp.0 as i32 & 0xffff)) {
            if matches!((wp.0 >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        let state = &mut *ptr;
        let pal = DialogPalette::for_theme(state.dark);
        let s = |v: f32| (v * state.dpi_scale).round() as i32;

        match msg {
            WM_CREATE => {
                let inset_x = s(12.0);
                let inset_y = if state.mode.multiline() {
                    s(10.0)
                } else {
                    s(8.0)
                };
                let mut edit_style = (WS_CHILD | WS_VISIBLE | WS_TABSTOP).0;
                if state.mode.multiline() {
                    edit_style |=
                        (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0;
                } else {
                    edit_style |= ES_AUTOHSCROLL as u32;
                }
                if state.mode == Mode::Secret {
                    edit_style |= ES_PASSWORD as u32;
                }
                if state.mode == Mode::View || state.mode == Mode::Confirm {
                    edit_style |= ES_READONLY as u32;
                }
                let hinst = GetModuleHandleW(None).unwrap_or_default();
                for i in 0..state.fields.len().max(1) {
                    let frame = state.field_rect(i);
                    let ex = frame.left + inset_x;
                    let ey = frame.top + inset_y;
                    let ew = (frame.right - frame.left - inset_x * 2).max(20);
                    let eh = (frame.bottom - frame.top - inset_y * 2).max(18);
                    let initial: Vec<u16>;
                    let value = if let Some((_, value)) = state.fields.get(i) {
                        initial = value.encode_utf16().chain([0]).collect();
                        initial.as_ptr()
                    } else {
                        state.initial.as_ptr()
                    };
                    if let Ok(edit) = CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("EDIT"),
                        PCWSTR(value),
                        WINDOW_STYLE(edit_style),
                        ex,
                        ey,
                        ew,
                        eh,
                        hwnd,
                        HMENU((EDIT_ID + i as i32) as *mut _),
                        hinst,
                        None,
                    ) {
                        if i == 0 {
                            state.edit_hwnd = edit;
                        }
                        if state.mode.multiline() && state.dark {
                            let _ = SetWindowTheme(edit, w!("DarkMode_Explorer"), None);
                        }
                        SendMessageW(
                            edit,
                            WM_SETFONT,
                            WPARAM(state.resources.body_font.0 as usize),
                            LPARAM(1),
                        );
                        const EM_SETLIMITTEXT: u32 = 0x00C5;
                        SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(MAX_TEXT), LPARAM(0));
                    } else {
                        return LRESULT(-1);
                    }
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let hdc = HDC(wp.0 as *mut _);
                SetTextColor(hdc, pal.text);
                SetBkColor(hdc, pal.surface);
                LRESULT(state.resources.edit_bg_brush.0 as isize)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint::paint(hwnd, state);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                let next = if pt_in_rect(state.close_rect, x, y) {
                    HoverTarget::Close
                } else if state.mode != Mode::View && pt_in_rect(state.cancel_rect, x, y) {
                    HoverTarget::Cancel
                } else if pt_in_rect(state.ok_rect, x, y) {
                    HoverTarget::Ok
                } else {
                    HoverTarget::None
                };
                if next != state.hover {
                    if next != HoverTarget::None {
                        let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            ..Default::default()
                        });
                    }
                    state.hover = next;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                state.hover = HoverTarget::None;
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                if pt_in_rect(state.close_rect, x, y)
                    || (state.mode != Mode::View && pt_in_rect(state.cancel_rect, x, y))
                {
                    state.done = true;
                    state.accepted = false;
                } else if pt_in_rect(state.ok_rect, x, y) {
                    accept_dialog(hwnd, state);
                } else if y < state.header_h {
                    let _ = ReleaseCapture();
                    SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION as usize),
                        LPARAM(0),
                    );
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
    fn keyboard_confirmation_is_explicit_while_text_and_view_use_enter() {
        for mode in [Mode::Multiline, Mode::Confirm] {
            assert!(!mode.accepts_enter(false));
            assert!(mode.accepts_enter(true));
        }
        for mode in [Mode::Text, Mode::View, Mode::Secret] {
            assert!(mode.accepts_enter(false));
        }
    }

    #[test]
    fn private_dialog_expires_while_owner_loop_is_suspended() {
        let _guard = crate::NATIVE_WINDOW_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let start = Instant::now();
        view_text_until(
            0,
            "Wisland 定时关闭测试",
            "测试",
            Some(start + Duration::from_millis(200)),
        );
        assert!(start.elapsed() >= Duration::from_millis(190));
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn overflowing_multiline_records_cannot_be_accepted_after_truncation() {
        let line = "a\n".repeat(MAX_TEXT / 2);
        assert!(!confirm_choice(0, "test", &line));
        assert!(prompt_text(0, "test", &line, true).is_none());
    }

    #[test]
    fn native_strategy_fields_roundtrip() {
        let _guard = crate::NATIVE_WINDOW_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let owner = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let helper = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(hwnd) =
                    unsafe { FindWindowW(DIALOG_CLASS, w!("Wisland 策略字段测试")) }
                    && unsafe { IsWindowVisible(hwnd).as_bool() }
                {
                    unsafe {
                        SendMessageW(hwnd, WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(0));
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = unsafe { PostThreadMessageW(owner, WM_QUIT, WPARAM(0), LPARAM(0)) };
        });
        let values = prompt_fields(
            0,
            "Wisland 策略字段测试",
            "仅试算",
            &[
                ("每次投入", "10.50"),
                ("起始日", "2026-01-31"),
                ("费率", "0.15"),
                ("截止日", ""),
            ],
        );
        helper.join().unwrap();
        assert_eq!(values.unwrap(), ["10.50", "2026-01-31", "0.15", ""]);
    }

    #[test]
    fn native_multiline_dialog_returns_unicode_text() {
        let _guard = crate::NATIVE_WINDOW_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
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
        let result = prompt_text(0, "Wisland 文本输入测试", "第一行\n第二行", true);
        assert_eq!(result.as_deref(), Some("第一行\r\n第二行"));
        assert!(helper.join().unwrap());
    }
}
