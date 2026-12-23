//! System backdrops for the composition panel and GDI popup windows.
use windows::Win32::{
    Foundation::{COLORREF, HWND, RECT},
    Graphics::{Dwm::*, Gdi::*},
    UI::{Controls::MARGINS, HiDpi::GetDpiForWindow, WindowsAndMessaging::GetClientRect},
};

pub(crate) fn backdrop(hwnd: HWND, dark: bool, kind: DWM_SYSTEMBACKDROP_TYPE, top: i32) -> bool {
    let set = |attr, value: i32| unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attr,
            (&value as *const i32).cast(),
            size_of::<i32>() as u32,
        )
    };
    // Win10 20H1+ & Win11 use attribute 20; Win10 1903/1909 used undocumented attribute 19.
    if set(DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark)).is_err() {
        let _ = set(DWMWINDOWATTRIBUTE(19), i32::from(dark));
    }
    let rounded = set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0).is_ok();
    let margins = if top < 0 {
        // Sheet-of-glass Mica panels draw their own header; disable the OS caption tint
        // (visible when users enable "Show accent color on title bars") and extend all 4 edges.
        let _ = set(DWMWA_CAPTION_COLOR, DWMWA_COLOR_NONE as i32);
        MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }
    } else {
        MARGINS {
            cyTopHeight: top,
            ..Default::default()
        }
    };
    let ok = set(DWMWA_SYSTEMBACKDROP_TYPE, kind.0).is_ok()
        && unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins).is_ok() };
    // On Windows 10, DWMWA_WINDOW_CORNER_PREFERENCE is unavailable; apply a clean
    // rounded window region for GDI transient popups (text/duration dialogs, tray menus).
    if !rounded && kind == DWMSBT_TRANSIENTWINDOW {
        apply_win10_round_region(hwnd, 12);
    }
    ok
}

fn physical_radius(radius: i32, dpi: u32) -> i32 {
    (radius * (if dpi == 0 { 96 } else { dpi as i32 }) + 48) / 96
}

#[test]
fn popup_corners_follow_monitor_dpi() {
    assert_eq!(
        [0, 96, 120, 144, 192].map(|dpi| physical_radius(12, dpi)),
        [12, 12, 15, 18, 24]
    );
}

fn apply_win10_round_region(hwnd: HWND, radius: i32) {
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
        return;
    }
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w <= 0 || h <= 0 {
        return;
    }
    unsafe {
        let radius = physical_radius(radius, GetDpiForWindow(hwnd));
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius * 2, radius * 2);
        if !rgn.is_invalid() && SetWindowRgn(hwnd, rgn, true) == 0 {
            let _ = DeleteObject(rgn);
        }
    }
}

pub(crate) fn acrylic(hwnd: HWND, dark: bool, top: i32) -> bool {
    backdrop(hwnd, dark, DWMSBT_TRANSIENTWINDOW, top)
}

pub(crate) fn fill(dc: HDC, rect: RECT, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &rect, brush);
        let _ = DeleteObject(brush);
    }
}

// GDI clears alpha when drawing glyphs and controls. Give them full coverage,
// leaving only the background tint translucent over the system acrylic.
pub(crate) fn paint_popup(
    target: HDC,
    bounds: RECT,
    bg: COLORREF,
    glass_height: i32,
    draw: impl FnOnce(HDC),
) {
    let (w, h) = (bounds.right, bounds.bottom);
    if w <= 0 || h <= 0 {
        return;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(target);
        let Ok(bitmap) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            fill(target, bounds, bg);
            draw(target);
            return;
        };
        let old = SelectObject(dc, bitmap);
        fill(dc, bounds, bg);
        draw(dc);
        // Keep native EDIT children outside the extended frame. Their GDI
        // pixels have zero alpha and would otherwise wash out on dark glass.
        let rows = glass_height.clamp(0, h) as usize;
        if rows > 0 {
            let _ = GdiFlush();
            let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), w as usize * rows);
            let base = bg.0.swap_bytes() >> 8;
            for (y, row) in pixels.chunks_exact_mut(w as usize).enumerate() {
                // Fade the tint to solid at the boundary with the input region.
                let alpha = if glass_height < h {
                    162 + 93 * y as u32 / rows as u32
                } else {
                    176
                };
                let channel = |shift: u32| (((base >> shift) & 255) * alpha + 127) / 255;
                let tint = alpha << 24 | channel(16) << 16 | channel(8) << 8 | channel(0);
                for pixel in row {
                    *pixel = if *pixel & 0xffffff == base {
                        tint
                    } else {
                        *pixel | 0xff000000
                    };
                }
            }
        }
        let _ = BitBlt(target, 0, 0, w, h, dc, 0, 0, SRCCOPY);
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap);
        let _ = DeleteDC(dc);
    }
}
