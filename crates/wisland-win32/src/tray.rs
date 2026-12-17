use std::{mem::size_of, rc::Rc, sync::Once};

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{
                ReleaseCapture, SetCapture, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
            },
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
pub const CMD_OPEN_LOGS: u16 = 10;
pub const CMD_AUTOSTART: u16 = 11;
pub const CMD_CHECK_UPDATE: u16 = 12;

pub(crate) const WM_TRAY_ICON: u32 = WM_APP + 2;
pub(crate) const TRAY_ICON_ID: u32 = 1;
const MENU_CLASS: PCWSTR = w!("WislandPopupMenu");
const TRAY_ICO: &[u8] = include_bytes!("../../../assets/wisland.ico");

fn load_embedded_tray_icon(target_px: i32) -> Option<HICON> {
    if TRAY_ICO.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([TRAY_ICO[0], TRAY_ICO[1]]);
    let ico_type = u16::from_le_bytes([TRAY_ICO[2], TRAY_ICO[3]]);
    let count = u16::from_le_bytes([TRAY_ICO[4], TRAY_ICO[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || TRAY_ICO.len() < 6 + count * 16 {
        return None;
    }
    let target = target_px.max(16);
    let mut best: Option<(i32, usize, usize)> = None;
    for i in 0..count {
        let off = 6 + i * 16;
        let w = match TRAY_ICO[off] {
            0 => 256,
            v => v as i32,
        };
        let size = u32::from_le_bytes(TRAY_ICO[off + 8..off + 12].try_into().ok()?) as usize;
        let img_off = u32::from_le_bytes(TRAY_ICO[off + 12..off + 16].try_into().ok()?) as usize;
        if size == 0 || img_off.checked_add(size)? > TRAY_ICO.len() {
            continue;
        }
        // Prefer the smallest icon >= target_px; otherwise the largest available.
        let better = match best {
            None => true,
            Some((bw, _, _)) => {
                (w >= target && (bw < target || w < bw)) || (w < target && bw < target && w > bw)
            }
        };
        if better {
            best = Some((w, img_off, size));
        }
    }
    let (_, img_off, size) = best?;
    let frame = &TRAY_ICO[img_off..img_off + size];
    unsafe {
        CreateIconFromResourceEx(frame, true, 0x0003_0000, target, target, LR_DEFAULTCOLOR).ok()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayMenuItem {
    Command {
        id: u16,
        label: String,
    },
    Font {
        id: u16,
        label: String,
        family: String,
    },
    Color {
        id: u16,
        label: String,
        color: wisland_core::theme::Rgba,
    },
    Separator,
}

pub struct TrayIcon<'window> {
    window: &'window IslandWindow,
    data: NOTIFYICONDATAW,
    owned_icon: Option<HICON>,
}

impl<'window> TrayIcon<'window> {
    pub fn new(
        window: &'window IslandWindow,
        tooltip: &str,
        items: Vec<TrayMenuItem>,
    ) -> Result<Self, Win32Error> {
        let icon_px = unsafe { GetSystemMetrics(SM_CXSMICON).max(16) };
        let owned_icon = load_embedded_tray_icon(icon_px);
        let hicon = match owned_icon {
            Some(icon) => icon,
            None => unsafe { LoadIconW(None, IDI_APPLICATION)? },
        };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(window.hwnd() as *mut _),
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: hicon,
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
            if let Some(icon) = owned_icon {
                let _ = unsafe { DestroyIcon(icon) };
            }
            return Err(Win32Error::TrayIconAddFailed);
        }
        Ok(Self {
            window,
            data,
            owned_icon,
        })
    }
}

impl Drop for TrayIcon<'_> {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data) };
        if let Some(icon) = self.owned_icon.take() {
            let _ = unsafe { DestroyIcon(icon) };
        }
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
    sample_font: Option<HFONT>,
    swatch: Option<COLORREF>,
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
    glass: bool,
    scale: f32,
    font: HFONT,
}

impl Drop for MenuState {
    fn drop(&mut self) {
        unsafe {
            for font in self.entries.iter().filter_map(|e| e.sample_font) {
                let _ = DeleteObject(font);
            }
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

fn create_menu_font(px: i32, family: &str) -> HFONT {
    unsafe {
        let mut lf = LOGFONTW {
            lfHeight: -px,
            lfWeight: FW_NORMAL.0 as i32,
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: CLEARTYPE_QUALITY,
            ..Default::default()
        };
        let name: Vec<u16> = family.encode_utf16().collect();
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
    let font = create_menu_font(s(13.0), "Microsoft YaHei UI");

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
                let (label, extra) = match item {
                    TrayMenuItem::Command { label, .. } => (label, 0),
                    TrayMenuItem::Font { label, .. } => (label, s(114.0)),
                    TrayMenuItem::Color { label, .. } => (label, s(26.0)),
                    TrayMenuItem::Separator => continue,
                };
                let wide: Vec<u16> = label.encode_utf16().collect();
                let mut sz = SIZE::default();
                if GetTextExtentPoint32W(hdc, &wide, &mut sz).as_bool() {
                    max_text_w = max_text_w.max(sz.cx + extra);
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
        let (id, label, sample_font, swatch) = match item {
            TrayMenuItem::Command { id, label } => (Some(*id), label.clone(), None, None),
            TrayMenuItem::Font { id, label, family } => {
                let font = create_menu_font(s(16.0), family);
                (
                    Some(*id),
                    label.clone(),
                    (!font.is_invalid()).then_some(font),
                    None,
                )
            }
            TrayMenuItem::Color { id, label, color } => (
                Some(*id),
                label.clone(),
                None,
                Some(rgb(color.r, color.g, color.b)),
            ),
            TrayMenuItem::Separator => (None, String::new(), None, None),
        };
        let h = if id.is_some() { item_h } else { sep_h };
        entries.push(MenuEntry {
            id,
            label,
            sample_font,
            swatch,
            y,
            h,
        });
        y += h;
    }
    let total_h = y + pad_y;
    // Leave room for both actions, the separator and ten complete previews.
    let work = monitor_work_at(cursor);
    let screen_cap = (work.bottom - work.top - s(24.0)).max(s(320.0));
    let max_h = if items
        .iter()
        .any(|i| matches!(i, TrayMenuItem::Font { .. } | TrayMenuItem::Color { .. }))
    {
        (2 * pad_y + 12 * item_h + sep_h).min(screen_cap)
    } else {
        s(560.0).min(screen_cap)
    };
    let win_h = total_h.min(max_h);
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
        glass: false,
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
            WS_POPUP,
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
        state.glass = crate::material::acrylic(menu_hwnd, dark, -1);
        let _ = ShowWindow(menu_hwnd, SW_SHOW);
        let _ = SetForegroundWindow(menu_hwnd);
        SetCapture(menu_hwnd);
    }

    let mut msg = MSG::default();
    unsafe {
        while !state.done {
            let ret = GetMessageW(&mut msg, None, 0, 0).0;
            if ret <= 0 {
                break;
            }
            if msg.hwnd != menu_hwnd
                && matches!(
                    msg.message,
                    WM_LBUTTONDOWN
                        | WM_RBUTTONDOWN
                        | WM_MBUTTONDOWN
                        | WM_NCLBUTTONDOWN
                        | WM_NCRBUTTONDOWN
                        | WM_NCMBUTTONDOWN
                )
            {
                state.done = true;
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = ReleaseCapture();
        let _ = DestroyWindow(menu_hwnd);
        let _ = PostMessageW(hwnd, WM_NULL, None, None);
    }

    state.selected
}

fn point_in_menu(hwnd: HWND, lp: LPARAM) -> Option<(i32, i32)> {
    let x = (lp.0 & 0xFFFF) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok()
        && x >= 0
        && x < rc.right
        && y >= 0
        && y < rc.bottom
    {
        Some((x, y))
    } else {
        None
    }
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
    let next = match state
        .hover
        .and_then(|h| selectable.iter().position(|&i| i == h))
    {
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

unsafe extern "system" fn menu_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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

                let (bg, hover_bg, text_col, sep_col, scroll_col) = if state.dark {
                    (
                        rgb(42, 44, 48),
                        rgb(64, 68, 74),
                        rgb(244, 246, 250),
                        rgb(77, 81, 86),
                        rgb(92, 100, 120),
                    )
                } else {
                    (
                        rgb(248, 250, 252),
                        rgb(226, 233, 240),
                        rgb(20, 22, 28),
                        rgb(228, 232, 240),
                        rgb(184, 192, 208),
                    )
                };

                crate::material::paint_popup(
                    hdc,
                    rc,
                    bg,
                    if state.glass { h } else { 0 },
                    |mem_dc| {
                        let old_font = SelectObject(mem_dc, state.font);
                        SetBkMode(mem_dc, TRANSPARENT);
                        SetTextColor(mem_dc, text_col);

                        let inset_x = s(6.0);
                        let rad = s(4.0);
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
                                if let Some(color) = entry.swatch {
                                    let diameter = s(15.0);
                                    let cy = (top + bottom - diameter) / 2;
                                    let brush = CreateSolidBrush(color);
                                    let pen = CreatePen(PS_SOLID, 1, scroll_col);
                                    let old_brush = SelectObject(mem_dc, brush);
                                    let old_pen = SelectObject(mem_dc, pen);
                                    let _ = Ellipse(
                                        mem_dc,
                                        tr.left,
                                        cy,
                                        tr.left + diameter,
                                        cy + diameter,
                                    );
                                    SelectObject(mem_dc, old_brush);
                                    SelectObject(mem_dc, old_pen);
                                    let _ = DeleteObject(brush);
                                    let _ = DeleteObject(pen);
                                    tr.left += s(26.0);
                                }
                                if let Some(font) = entry.sample_font {
                                    let mut sample_rect = RECT {
                                        left: tr.right - s(108.0),
                                        ..tr
                                    };
                                    tr.right = sample_rect.left - s(6.0);
                                    let mut sample: Vec<_> = "Hello 灵动".encode_utf16().collect();
                                    let previous = SelectObject(mem_dc, font);
                                    DrawTextW(
                                        mem_dc,
                                        &mut sample,
                                        &mut sample_rect,
                                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                                    );
                                    SelectObject(mem_dc, previous);
                                }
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
                            let thumb_h = ((state.view_h as f32 / state.total_h as f32)
                                * (h - 12) as f32)
                                .clamp(20.0, (h - 12) as f32)
                                as i32;
                            let thumb_y = 6
                                + ((state.scroll as f32 / max_scroll) * (h - 12 - thumb_h) as f32)
                                    as i32;
                            let sb = CreateSolidBrush(scroll_col);
                            let sp = CreatePen(PS_NULL, 0, COLORREF(0));
                            let ob = SelectObject(mem_dc, sb);
                            let op = SelectObject(mem_dc, sp);
                            let _ =
                                RoundRect(mem_dc, w - 5, thumb_y, w - 2, thumb_y + thumb_h, 3, 3);
                            SelectObject(mem_dc, ob);
                            SelectObject(mem_dc, op);
                            let _ = DeleteObject(sb);
                            let _ = DeleteObject(sp);
                        }

                        SelectObject(mem_dc, old_font);
                    },
                );
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let next = point_in_menu(hwnd, lp).and_then(|(_, y)| hit_entry(state, y));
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
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                if point_in_menu(hwnd, lp).is_none() {
                    state.done = true;
                }
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                if let Some((_, y)) = point_in_menu(hwnd, lp)
                    && let Some(idx) = hit_entry(state, y)
                {
                    state.selected = state.entries[idx].id;
                    state.done = true;
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                state.done = true;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_embedded_wisland_tray_icon() {
        let icon = load_embedded_tray_icon(32).expect("embedded wisland.ico should decode");
        assert!(!icon.is_invalid());
        unsafe {
            let _ = DestroyIcon(icon);
        }
    }
}
