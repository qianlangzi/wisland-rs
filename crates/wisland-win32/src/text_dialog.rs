use std::sync::Once;

use windows::Win32::Foundation::{
    COLORREF, HWND, LPARAM, LRESULT, RECT, RPC_E_CHANGED_MODE, WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{SetWindowTheme, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, IsWindowEnabled, ReleaseCapture, SetFocus, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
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

pub(crate) struct DialogPalette {
    pub bg: COLORREF,
    pub surface: COLORREF,
    pub surface_alt: COLORREF,
    pub footer: COLORREF,
    pub border: COLORREF,
    pub input_border: COLORREF,
    pub focus_border: COLORREF,
    pub text: COLORREF,
    pub text_muted: COLORREF,
    pub btn_secondary: COLORREF,
    pub btn_secondary_hover: COLORREF,
    pub btn_primary: COLORREF,
    pub btn_primary_hover: COLORREF,
    pub btn_primary_fg: COLORREF,
    pub close_hover: COLORREF,
    pub danger: COLORREF,
    pub pill_bg: COLORREF,
    pub pill_active: COLORREF,
    pub pill_active_fg: COLORREF,
}

impl DialogPalette {
    pub(crate) fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                bg: rgb(28, 31, 38),
                surface: rgb(36, 40, 49),
                surface_alt: rgb(42, 47, 58),
                footer: rgb(24, 27, 33),
                border: rgb(52, 57, 68),
                input_border: rgb(62, 68, 82),
                focus_border: rgb(96, 165, 250),
                text: rgb(241, 245, 249),
                text_muted: rgb(148, 163, 184),
                btn_secondary: rgb(42, 47, 58),
                btn_secondary_hover: rgb(54, 60, 74),
                btn_primary: rgb(59, 130, 246),
                btn_primary_hover: rgb(96, 165, 250),
                btn_primary_fg: rgb(255, 255, 255),
                close_hover: rgb(58, 63, 76),
                danger: rgb(248, 113, 113),
                pill_bg: rgb(36, 40, 49),
                pill_active: rgb(59, 130, 246),
                pill_active_fg: rgb(255, 255, 255),
            }
        } else {
            Self {
                bg: rgb(249, 250, 252),
                surface: rgb(255, 255, 255),
                surface_alt: rgb(243, 245, 249),
                footer: rgb(244, 246, 250),
                border: rgb(226, 232, 240),
                input_border: rgb(203, 213, 225),
                focus_border: rgb(37, 99, 235),
                text: rgb(15, 23, 42),
                text_muted: rgb(100, 116, 139),
                btn_secondary: rgb(255, 255, 255),
                btn_secondary_hover: rgb(241, 245, 249),
                btn_primary: rgb(37, 99, 235),
                btn_primary_hover: rgb(29, 78, 216),
                btn_primary_fg: rgb(255, 255, 255),
                close_hover: rgb(226, 232, 240),
                danger: rgb(220, 38, 38),
                pill_bg: rgb(241, 245, 249),
                pill_active: rgb(37, 99, 235),
                pill_active_fg: rgb(255, 255, 255),
            }
        }
    }
}

struct DialogState {
    title: String,
    hint: String,
    glass: bool,
    initial: Vec<u16>,
    fields: Vec<(String, String)>,
    results: Vec<String>,
    confirm_mode: bool,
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

pub fn prompt_fields(
    owner: isize,
    title: &str,
    hint: &str,
    fields: &[(&str, &str)],
) -> Option<Vec<String>> {
    if !(1..=6).contains(&fields.len()) {
        return None;
    }
    show_dialog(owner, title, "", false, false, false, hint, fields, None)
}

pub fn prompt_text(owner: isize, title: &str, initial: &str, multiline: bool) -> Option<String> {
    let hint = if multiline {
        "按 Enter 换行，按 Ctrl + Enter 确定。"
    } else {
        ""
    };
    text_dialog(owner, title, initial, multiline, false, false, hint)
}

pub fn prompt_list(owner: isize, title: &str, initial: &str) -> Option<String> {
    text_dialog(
        owner,
        title,
        initial,
        true,
        false,
        false,
        "每行一项，按 Ctrl + Enter 确定。",
    )
}

pub fn prompt_secret(owner: isize, title: &str) -> Option<String> {
    text_dialog(
        owner,
        title,
        "",
        false,
        true,
        false,
        "留空并确定将清除已保存的值。",
    )
}

pub fn view_text(owner: isize, title: &str, text: &str) {
    let _ = text_dialog(owner, title, text, true, false, true, "");
}

pub fn view_text_until(
    owner: isize,
    title: &str,
    text: &str,
    deadline: Option<std::time::Instant>,
) {
    let _ = show_dialog(owner, title, text, true, false, true, "", &[], deadline);
}

pub fn pick_open_file(owner: isize, title: &str) -> Option<String> {
    pick_single_path(owner, title, FOS_FILEMUSTEXIST)
}

pub fn confirm_choice(owner: isize, title: &str, detail: &str) -> bool {
    // Show long paths and consent notices in a scrollable read-only control.
    show_dialog_inner(
        owner,
        title,
        detail,
        true,
        false,
        false,
        "按 Ctrl + Enter 确定，按 Esc 取消。",
        &[],
        None,
        true,
    )
    .is_some()
}

pub fn pick_folder(owner: isize, title: &str) -> Option<String> {
    pick_single_path(owner, title, FOS_PICKFOLDERS | FOS_PATHMUSTEXIST)
}

fn pick_single_path(
    owner: isize,
    title: &str,
    options: windows::Win32::UI::Shell::FILEOPENDIALOGOPTIONS,
) -> Option<String> {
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
        dialog
            .SetOptions(opts | options | FOS_FORCEFILESYSTEM)
            .ok()?;
        dialog.Show(HWND(owner as *mut _)).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

pub fn pick_open_files(owner: isize, title: &str) -> Vec<String> {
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
            return Vec::new();
        }
        let _apartment = Apartment(init.is_ok());
        let Ok(dialog): windows::core::Result<IFileOpenDialog> =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let wide_title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let _ = dialog.SetTitle(PCWSTR(wide_title.as_ptr()));
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog
            .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT);
        if dialog.Show(HWND(owner as *mut _)).is_err() {
            return Vec::new();
        }
        let Ok(items) = dialog.GetResults() else {
            return Vec::new();
        };
        let count = items.GetCount().unwrap_or(0);
        let mut paths = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(item) = items.GetItemAt(i)
                && let Ok(raw) = item.GetDisplayName(SIGDN_FILESYSPATH)
            {
                if let Ok(path) = raw.to_string() {
                    paths.push(path);
                }
                CoTaskMemFree(Some(raw.0.cast()));
            }
        }
        paths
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

pub(crate) fn create_ui_font(px: i32, weight: i32) -> HFONT {
    unsafe {
        let mut lf = LOGFONTW {
            lfHeight: -px,
            lfWeight: weight,
            lfQuality: ANTIALIASED_QUALITY,
            ..Default::default()
        };
        let name: Vec<u16> = "Microsoft YaHei UI".encode_utf16().collect();
        let n = name.len().min(lf.lfFaceName.len() - 1);
        lf.lfFaceName[..n].copy_from_slice(&name[..n]);
        CreateFontIndirectW(&lf)
    }
}

pub(crate) fn pt_in_rect(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

pub(crate) fn compute_center_pos(owner: HWND, w: i32, h: i32) -> (i32, i32) {
    unsafe {
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let nearest = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(nearest, &mut monitor).as_bool() {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut monitor.rcWork as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        let work = monitor.rcWork;
        let mut cx = (work.left + work.right) / 2;
        let mut cy = (work.top + work.bottom) / 2;
        if !owner.is_invalid() {
            let mut r = RECT::default();
            if GetWindowRect(owner, &mut r).is_ok()
                && (r.right - r.left) >= 240
                && (r.bottom - r.top) >= 180
            {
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
    hint: &str,
) -> Option<String> {
    show_dialog(
        owner,
        title,
        initial,
        multiline,
        password,
        readonly,
        hint,
        &[],
        None,
    )?
    .pop()
}

#[allow(clippy::too_many_arguments)]
fn show_dialog(
    owner: isize,
    title: &str,
    initial: &str,
    multiline: bool,
    password: bool,
    readonly: bool,
    hint: &str,
    fields: &[(&str, &str)],
    deadline: Option<std::time::Instant>,
) -> Option<Vec<String>> {
    show_dialog_inner(
        owner, title, initial, multiline, password, readonly, hint, fields, deadline, false,
    )
}

#[allow(clippy::too_many_arguments)]
fn show_dialog_inner(
    owner: isize,
    title: &str,
    initial: &str,
    multiline: bool,
    password: bool,
    readonly: bool,
    hint: &str,
    fields: &[(&str, &str)],
    deadline: Option<std::time::Instant>,
    confirm_mode: bool,
) -> Option<Vec<String>> {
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
    let (x, y) = compute_center_pos(owner_hwnd, win_w, win_h);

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
        confirm_mode,
        multiline,
        readonly,
        password,
        dark,
        dpi_scale: scale,
        edit_hwnd: HWND::default(),
        title_font: create_ui_font(s(15.5), FW_SEMIBOLD.0 as i32),
        body_font: create_ui_font(s(13.0), FW_NORMAL.0 as i32),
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

    // A modal popup must stay above its disabled owner, including a topmost island.
    // Let Windows maintain that order for the lifetime of the dialog.
    let ex_style = if owner_hwnd.is_invalid() {
        WS_EX_APPWINDOW
    } else {
        WS_EX_TOOLWINDOW
    };

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            DIALOG_CLASS,
            PCWSTR(title_w.as_ptr()),
            WS_POPUP | WS_CLIPCHILDREN,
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

    // The owner's frame loop is suspended during a modal view. Wake this loop
    // independently so private calculations cannot outlive the reveal interval.
    if let Some(end) = deadline {
        let remaining = end.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero()
            || unsafe { SetTimer(hwnd, 1, remaining.as_millis().clamp(1, 30_000) as u32, None) }
                == 0
        {
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        }
    }
    let disable_owner =
        !owner_hwnd.is_invalid() && unsafe { IsWindowEnabled(owner_hwnd).as_bool() };
    unsafe {
        if disable_owner {
            let _ = EnableWindow(owner_hwnd, false);
        }
        state.glass = crate::material::acrylic(hwnd, dark, input_top);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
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

    let mut msg = MSG::default();
    unsafe {
        while !state.done {
            let ret = GetMessageW(&mut msg, None, 0, 0).0;
            if ret == 0 {
                PostQuitMessage(msg.wParam.0 as i32);
            }
            if ret <= 0 || deadline.is_some_and(|end| std::time::Instant::now() >= end) {
                break;
            }
            if msg.message == WM_KEYDOWN {
                let vk = msg.wParam.0 as u16;
                if vk == 9 && !state.fields.is_empty() {
                    let reverse = GetKeyState(16) < 0;
                    if let Ok(next) = GetNextDlgTabItem(hwnd, msg.hwnd, reverse) {
                        let _ = SetFocus(next);
                        SendMessageW(next, EM_SETSEL, WPARAM(0), LPARAM(-1));
                    }
                    continue;
                }
                if vk == VK_ESCAPE.0 {
                    state.done = true;
                    state.accepted = false;
                    break;
                }
                if vk == VK_RETURN.0 {
                    let ctrl_down = (GetKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0;
                    if state.confirm_mode && !ctrl_down {
                        continue;
                    }
                    if !state.multiline || ctrl_down || state.readonly {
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
        if disable_owner {
            let _ = EnableWindow(owner_hwnd, true);
        }
        let _ = DestroyWindow(hwnd);
    }

    if state.accepted {
        Some(std::mem::take(&mut state.results))
    } else {
        None
    }
}

fn accept_dialog(hwnd: HWND, state: &mut DialogState) {
    unsafe {
        if !state.confirm_mode {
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

pub(crate) fn fill_round_rect(
    hdc: HDC,
    r: RECT,
    rad: i32,
    fill: COLORREF,
    stroke: Option<COLORREF>,
) {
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

pub(crate) fn draw_centered_text(
    hdc: HDC,
    r: RECT,
    text: &str,
    font: HFONT,
    color: COLORREF,
    left_align: bool,
) {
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
        let state = &mut *ptr;
        let pal = DialogPalette::for_theme(state.dark);
        let s = |v: f32| (v * state.dpi_scale).round() as i32;

        match msg {
            WM_CREATE => {
                let inset_x = s(12.0);
                let inset_y = if state.multiline { s(10.0) } else { s(8.0) };
                let mut edit_style = (WS_CHILD | WS_VISIBLE | WS_TABSTOP).0;
                if state.multiline {
                    edit_style |=
                        (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0;
                } else {
                    edit_style |= ES_AUTOHSCROLL as u32;
                }
                if state.password {
                    edit_style |= ES_PASSWORD as u32;
                }
                if state.readonly || state.confirm_mode {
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
                        if state.multiline && state.dark {
                            let _ = SetWindowTheme(edit, w!("DarkMode_Explorer"), None);
                        }
                        SendMessageW(
                            edit,
                            WM_SETFONT,
                            WPARAM(state.body_font.0 as usize),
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
                LRESULT(state.edit_bg_brush.0 as isize)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                crate::material::paint_popup(
                    hdc,
                    rc,
                    pal.bg,
                    if state.glass {
                        state.input_frame.top
                    } else {
                        0
                    },
                    |hdc| {
                        let footer = RECT {
                            top: state.ok_rect.top - s(14.0),
                            ..rc
                        };
                        crate::material::fill(hdc, footer, pal.footer);
                        crate::material::fill(
                            hdc,
                            RECT {
                                bottom: footer.top + 1,
                                ..footer
                            },
                            pal.border,
                        );

                        // Title
                        let title_r = RECT {
                            left: state.input_frame.left,
                            top: s(4.0),
                            right: state.close_rect.left - s(8.0),
                            bottom: state.header_h,
                        };
                        draw_centered_text(
                            hdc,
                            title_r,
                            &state.title,
                            state.title_font,
                            pal.text,
                            true,
                        );

                        if !state.hint.is_empty() {
                            let hint = RECT {
                                top: state.header_h - s(8.0),
                                bottom: state.input_frame.top - s(6.0),
                                right: state.input_frame.right,
                                ..title_r
                            };
                            draw_centered_text(
                                hdc,
                                hint,
                                &state.hint,
                                state.btn_font,
                                pal.text_muted,
                                true,
                            );
                        }

                        // Soft circular neutral close button (no harsh red box)
                        if state.hover == HoverTarget::Close {
                            fill_round_rect(hdc, state.close_rect, s(14.0), pal.close_hover, None);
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

                        // Input rounded surface container (clean 8px radius + full focus ring)
                        if !state.confirm_mode {
                            for i in 0..state.fields.len().max(1) {
                                let frame = state.field_rect(i);
                                if let Some((label, _)) = state.fields.get(i) {
                                    let label_rect = RECT {
                                        left: state.input_frame.left,
                                        right: frame.left - s(8.),
                                        ..frame
                                    };
                                    draw_centered_text(
                                        hdc,
                                        label_rect,
                                        label,
                                        state.body_font,
                                        pal.text_muted,
                                        true,
                                    );
                                }
                                let focused = !state.readonly
                                    && windows::Win32::UI::Input::KeyboardAndMouse::GetFocus()
                                        == GetDlgItem(hwnd, EDIT_ID + i as i32).unwrap_or_default();
                                fill_round_rect(
                                    hdc,
                                    frame,
                                    s(8.0),
                                    pal.surface,
                                    Some(if focused {
                                        pal.focus_border
                                    } else {
                                        pal.input_border
                                    }),
                                );
                            }
                        }

                        // Compact right-aligned pill-rounded footer buttons
                        if !state.readonly {
                            let cancel_bg = if state.hover == HoverTarget::Cancel {
                                pal.btn_secondary_hover
                            } else {
                                pal.btn_secondary
                            };
                            fill_round_rect(
                                hdc,
                                state.cancel_rect,
                                s(8.0),
                                cancel_bg,
                                Some(pal.input_border),
                            );
                            draw_centered_text(
                                hdc,
                                state.cancel_rect,
                                "取消",
                                state.btn_font,
                                pal.text,
                                false,
                            );
                        }
                        let ok_bg = if state.hover == HoverTarget::Ok {
                            pal.btn_primary_hover
                        } else {
                            pal.btn_primary
                        };
                        fill_round_rect(hdc, state.ok_rect, s(8.0), ok_bg, None);
                        draw_centered_text(
                            hdc,
                            state.ok_rect,
                            if state.readonly { "关闭" } else { "确定" },
                            state.btn_font,
                            pal.btn_primary_fg,
                            false,
                        );
                    },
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
                    || (!state.readonly && pt_in_rect(state.cancel_rect, x, y))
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
            WM_COMMAND
                if (EDIT_ID..EDIT_ID + 6).contains(&(wp.0 as i32 & 0xffff))
                    && matches!((wp.0 >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) =>
            {
                let _ = InvalidateRect(hwnd, None, false);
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
