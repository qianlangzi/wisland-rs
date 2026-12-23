//! Shared drawing primitives and GDI resources for native editing dialogs.
mod modal;
pub(crate) use modal::{EM_SETSEL, ModalWindow, owner_scale, register_class};
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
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

pub(crate) struct DialogResources {
    pub title_font: HFONT,
    pub body_font: HFONT,
    pub small_font: HFONT,
    pub btn_font: HFONT,
    pub edit_bg_brush: HBRUSH,
}

impl DialogResources {
    pub fn new(scale: f32, pal: &DialogPalette) -> Self {
        let s = |v: f32| (v * scale).round() as i32;
        Self {
            title_font: create_ui_font(s(15.5), FW_SEMIBOLD.0 as i32),
            body_font: create_ui_font(s(13.0), FW_NORMAL.0 as i32),
            small_font: create_ui_font(s(11.5), FW_NORMAL.0 as i32),
            btn_font: create_ui_font(s(12.5), FW_MEDIUM.0 as i32),
            edit_bg_brush: unsafe { CreateSolidBrush(pal.surface) },
        }
    }
}

impl Drop for DialogResources {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.title_font,
                self.body_font,
                self.small_font,
                self.btn_font,
            ] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush);
            }
        }
    }
}

fn create_ui_font(px: i32, weight: i32) -> HFONT {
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

fn compute_center_pos(owner: HWND, w: i32, h: i32) -> (i32, i32) {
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
