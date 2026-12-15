//! System backdrops for the composition panel and GDI popup windows.
use windows::Win32::{
    Foundation::{COLORREF, HWND, RECT},
    Graphics::{Dwm::*, Gdi::*},
    UI::Controls::MARGINS,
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
    let _ = set(DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
    let _ = set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
    let margins = MARGINS {
        cyTopHeight: top,
        ..Default::default()
    };
    set(DWMWA_SYSTEMBACKDROP_TYPE, kind.0).is_ok()
        && unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins).is_ok() }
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
