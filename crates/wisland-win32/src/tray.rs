use std::{mem::size_of, rc::Rc, sync::Once};

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::{
            Dwm::{
                DWM_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWA_BORDER_COLOR,
                DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute,
            },
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP},
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    Win32Error, popup_theme_dark,
    window::{IslandWindow, WM_WISLAND_TRAY_COMMAND},
};

pub const CMD_THEME_AUTO: u16 = 1;
pub const CMD_THEME_LIGHT: u16 = 2;
pub const CMD_THEME_DARK: u16 = 3;
pub const CMD_THEME_ROUGE: u16 = 4;
pub const CMD_THEME_SKY: u16 = 5;
pub const CMD_TOGGLE_EXPAND: u16 = 6;
pub const CMD_TOGGLE_PASSTHROUGH: u16 = 7;
pub const CMD_EXIT: u16 = 8;
pub const CMD_SETTINGS: u16 = 9;

pub(crate) const WM_TRAY_ICON: u32 = WM_APP + 2;
pub(crate) const TRAY_ICON_ID: u32 = 1;
const MENU_CLASS: PCWSTR = w!("WislandPopupMenu");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayMenuItem {
    Command { id: u16, label: String },
    Separator,
}

pub struct TrayIcon<'window> {
    window: &'window IslandWindow,
    data: NOTIFYICONDATAW,
}

impl<'window> TrayIcon<'window> {
    pub fn new(
        window: &'window IslandWindow,
        tooltip: &str,
        items: Vec<TrayMenuItem>,
    ) -> Result<Self, Win32Error> {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(window.hwnd() as *mut _),
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: unsafe { LoadIconW(None, IDI_APPLICATION)? },
            ..Default::default()
        };
        let mut offset = 0;
        for character in tooltip.chars() {
            let end = offset + character.len_utf16();
            if character == '\0' || end >= data.szTip.len() {
                break;
            }
            character.encode_utf16(&mut data.szTip[offset..end]);
            offset = end;
        }
        window.attach_tray_menu(Rc::from(items))?;
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
            window.detach_tray_menu();
            return Err(Win32Error::TrayIconAddFailed);
        }
        Ok(Self { window, data })
    }
}

impl Drop for TrayIcon<'_> {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data) };
        self.window.detach_tray_menu();
    }
}

pub(crate) fn show_menu(hwnd: HWND, items: &[TrayMenuItem]) {
    if let Some(command) = choose_menu(hwnd, items) {
        let _ = unsafe {
            PostMessageW(
                hwnd,
                WM_WISLAND_TRAY_COMMAND,
                WPARAM(command as usize),
                None,
            )
        };
    }
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

struct MenuEntry {
    id: Option<u16>,
    label: String,
    y: i32,
    h: i32,
}

struct MenuState {
    entries: Vec<MenuEntry>,
    total_h: i32,
    view_h: i32,
    scroll: i32,
    hover: Option<usize>,
    selected: Option<u16>,
    done: bool,
    dark: bool,
    scale: f32,
    font: HFONT,
}

impl Drop for MenuState {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font);
            }
        }
    }
}

fn ensure_menu_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(menu_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: MENU_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

fn create_menu_font(px: i32) -> HFONT {
    unsafe {
        let mut lf = LOGFONTW {
            lfHeight: -px,
            lfWeight: FW_NORMAL.0 as i32,
            lfQuality: CLEARTYPE_QUALITY,
            ..Default::default()
        };
        let name: Vec<u16> = "Microsoft YaHei UI".encode_utf16().collect();
        let n = name.len().min(lf.lfFaceName.len() - 1);
        lf.lfFaceName[..n].copy_from_slice(&name[..n]);
        CreateFontIndirectW(&lf)
    }
}

fn monitor_work_at(pt: POINT) -> RECT {
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            return info.rcWork;
        }
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        work
    }
}

pub(crate) fn choose_menu(hwnd: HWND, items: &[TrayMenuItem]) -> Option<u16> {
    if items.is_empty() {
        return None;
    }
    ensure_menu_class();
    let mut cursor = POINT::default();
    if unsafe { GetCursorPos(&mut cursor) }.is_err() {
        return None;
    }

    let dpi = unsafe {
        if !hwnd.is_invalid() {
            GetDpiForWindow(hwnd)
        } else {
            96
        }
    };
    let scale = (dpi as f32 / 96.0).clamp(1.0, 2.5);
    let s = |v: f32| (v * scale).round() as i32;
    let font = create_menu_font(s(13.0));

    let pad_y = s(6.0);
    let item_h = s(32.0);
    let sep_h = s(9.0);

    // Measure text widths
    let mut max_text_w = s(120.0);
    unsafe {
        let hdc = GetDC(None);
        if !hdc.is_invalid() {
            let old = SelectObject(hdc, font);
            for item in items {
                if let TrayMenuItem::Command { label, .. } = item {
                    let wide: Vec<u16> = label.encode_utf16().collect();
                    let mut sz = SIZE::default();
                    if GetTextExtentPoint32W(hdc, &wide, &mut sz).as_bool() {
                        max_text_w = max_text_w.max(sz.cx);
                    }
                }
            }
            SelectObject(hdc, old);
            ReleaseDC(None, hdc);
        }
    }
    let win_w = (max_text_w + s(38.0)).clamp(s(148.0), s(340.0));

    let mut entries = Vec::with_capacity(items.len());
    let mut y = pad_y;
    for item in items {
        match item {
            TrayMenuItem::Command { id, label } => {
                entries.push(MenuEntry {
                    id: Some(*id),
                    label: label.clone(),
                    y,
                    h: item_h,
                });
                y += item_h;
            }
            TrayMenuItem::Separator => {
                entries.push(MenuEntry {
                    id: None,
                    label: String::new(),
                    y,
                    h: sep_h,
                });
                y += sep_h;
            }
        }
    }
    let total_h = y + pad_y;
    let max_h = s(380.0);
    let win_h = total_h.min(max_h);

    let work = monitor_work_at(cursor);
    let x = if cursor.x + win_w <= work.right - 6 {
        cursor.x.max(work.left + 6)
    } else {
        (cursor.x - win_w).max(work.left + 6)
    };
    let y = if cursor.y + win_h <= work.bottom - 6 {
        cursor.y.max(work.top + 6)
    } else {
        (cursor.y - win_h).max(work.top + 6)
    };

    let dark = popup_theme_dark();
    let mut state = Box::new(MenuState {
        entries,
        total_h,
        view_h: win_h,
        scroll: 0,
        hover: None,
        selected: None,
        done: false,
        dark,
        scale,
        font,
    });

    let hinst = unsafe { GetModuleHandleW(None) }.ok()?;
    let state_ptr = (&mut *state as *mut MenuState) as *const std::ffi::c_void;
    let menu_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            MENU_CLASS,
            PCWSTR::null(),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            win_w,
            win_h,
            hwnd,
            None,
            hinst,
            Some(state_ptr),
        )
        .ok()?
    };

    unsafe {
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            menu_hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let border_col = if dark {
            rgb(58, 64, 80).0
        } else {
            rgb(214, 220, 232).0
        };
        let _ = DwmSetWindowAttribute(
            menu_hwnd,
            DWMWA_BORDER_COLOR,
            (&border_col as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        let _ = SetForegroundWindow(menu_hwnd);
    }

    let mut msg = MSG::default();
    unsafe {
        while !state.done {
            let ret = GetMessageW(&mut msg, None, 0, 0).0;
            if ret <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(menu_hwnd);
        let _ = PostMessageW(hwnd, WM_NULL, None, None);
    }

    state.selected
}

fn hit_entry(state: &MenuState, y: i32) -> Option<usize> {
    let wy = y + state.scroll;
    state
        .entries
        .iter()
        .enumerate()
        .find(|(_, e)| e.id.is_some() && wy >= e.y && wy < e.y + e.h)
        .map(|(i, _)| i)
}

fn move_hover(state: &mut MenuState, delta: isize) {
    let selectable: Vec<usize> = state
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.id.is_some())
        .map(|(i, _)| i)
        .collect();
    if selectable.is_empty() {
        return;
    }
    let next = match state.hover.and_then(|h| selectable.iter().position(|&i| i == h)) {
        Some(pos) => {
            let len = selectable.len() as isize;
            selectable[((pos as isize + delta).rem_euclid(len)) as usize]
        }
        None => {
            if delta >= 0 {
                selectable[0]
            } else {
                *selectable.last().unwrap()
            }
        }
    };
    state.hover = Some(next);
    let e = &state.entries[next];
    let max_scroll = (state.total_h - state.view_h).max(0);
    if e.y < state.scroll {
        state.scroll = e.y.clamp(0, max_scroll);
    } else if e.y + e.h > state.scroll + state.view_h {
        state.scroll = (e.y + e.h - state.view_h).clamp(0, max_scroll);
    }
}

unsafe extern "system" fn menu_wnd_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut MenuState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let state = &mut *ptr;
        let s = |v: f32| (v * state.scale).round() as i32;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);

                let mem_dc = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, w, h);
                let old_bmp = SelectObject(mem_dc, bmp);

                let (bg, hover_bg, text_col, sep_col, scroll_col) = if state.dark {
                    (
                        rgb(30, 32, 40),
                        rgb(52, 58, 76),
                        rgb(244, 246, 250),
                        rgb(48, 52, 66),
                        rgb(92, 100, 120),
                    )
                } else {
                    (
                        rgb(250, 251, 253),
                        rgb(230, 238, 252),
                        rgb(20, 22, 28),
                        rgb(228, 232, 240),
                        rgb(184, 192, 208),
                    )
                };

                let bg_brush = CreateSolidBrush(bg);
                FillRect(mem_dc, &rc, bg_brush);
                let _ = DeleteObject(bg_brush);

                let old_font = SelectObject(mem_dc, state.font);
                SetBkMode(mem_dc, TRANSPARENT);
                SetTextColor(mem_dc, text_col);

                let inset_x = s(6.0);
                let rad = s(8.0);
                for (idx, entry) in state.entries.iter().enumerate() {
                    let top = entry.y - state.scroll;
                    let bottom = top + entry.h;
                    if bottom < 0 || top > h {
                        continue;
                    }
                    if entry.id.is_none() {
                        let sy = (top + bottom) / 2;
                        let pen = CreatePen(PS_SOLID, 1, sep_col);
                        let old_p = SelectObject(mem_dc, pen);
                        let _ = MoveToEx(mem_dc, s(12.0), sy, None);
                        let _ = LineTo(mem_dc, w - s(12.0), sy);
                        SelectObject(mem_dc, old_p);
                        let _ = DeleteObject(pen);
                    } else {
                        if state.hover == Some(idx) {
                            let hb = CreateSolidBrush(hover_bg);
                            let hp = CreatePen(PS_NULL, 0, COLORREF(0));
                            let ob = SelectObject(mem_dc, hb);
                            let op = SelectObject(mem_dc, hp);
                            let _ = RoundRect(
                                mem_dc,
                                inset_x,
                                top + 1,
                                w - inset_x,
                                bottom - 1,
                                rad * 2,
                                rad * 2,
                            );
                            SelectObject(mem_dc, ob);
                            SelectObject(mem_dc, op);
                            let _ = DeleteObject(hb);
                            let _ = DeleteObject(hp);
                        }
                        let mut tr = RECT {
                            left: s(16.0),
                            top,
                            right: w - s(16.0),
                            bottom,
                        };
                        let mut wide: Vec<u16> = entry.label.encode_utf16().collect();
                        DrawTextW(
                            mem_dc,
                            &mut wide,
                            &mut tr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                    }
                }

                // Subtle scrollbar thumb when content overflows
                if state.total_h > state.view_h {
                    let max_scroll = (state.total_h - state.view_h).max(1) as f32;
                    let thumb_h = ((state.view_h as f32 / state.total_h as f32) * (h - 12) as f32)
                        .clamp(20.0, (h - 12) as f32) as i32;
                    let thumb_y = 6
                        + ((state.scroll as f32 / max_scroll) * (h - 12 - thumb_h) as f32) as i32;
                    let sb = CreateSolidBrush(scroll_col);
                    let sp = CreatePen(PS_NULL, 0, COLORREF(0));
                    let ob = SelectObject(mem_dc, sb);
                    let op = SelectObject(mem_dc, sp);
                    let _ = RoundRect(mem_dc, w - 5, thumb_y, w - 2, thumb_y + thumb_h, 3, 3);
                    SelectObject(mem_dc, ob);
                    SelectObject(mem_dc, op);
                    let _ = DeleteObject(sb);
                    let _ = DeleteObject(sp);
                }

                SelectObject(mem_dc, old_font);
                let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
                SelectObject(mem_dc, old_bmp);
                let _ = DeleteObject(bmp);
                let _ = DeleteDC(mem_dc);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                let next = hit_entry(state, y);
                if next != state.hover {
                    state.hover = next;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                let max_scroll = (state.total_h - state.view_h).max(0);
                if max_scroll > 0 {
                    let step = s(32.0);
                    let next = (state.scroll - (delta / 120) * step).clamp(0, max_scroll);
                    if next != state.scroll {
                        state.scroll = next;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                if let Some(idx) = hit_entry(state, y) {
                    state.selected = state.entries[idx].id;
                    state.done = true;
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wp.0 as u16;
                if vk == VK_ESCAPE.0 {
                    state.done = true;
                } else if vk == VK_UP.0 {
                    move_hover(state, -1);
                    let _ = InvalidateRect(hwnd, None, false);
                } else if vk == VK_DOWN.0 {
                    move_hover(state, 1);
                    let _ = InvalidateRect(hwnd, None, false);
                } else if vk == VK_RETURN.0 {
                    if let Some(idx) = state.hover {
                        state.selected = state.entries[idx].id;
                    }
                    state.done = true;
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) == WA_INACTIVE as usize {
                    state.done = true;
                }
                LRESULT(0)
            }
            WM_CLOSE | WM_DESTROY => {
                state.done = true;
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
