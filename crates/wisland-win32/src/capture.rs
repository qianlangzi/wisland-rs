use std::{mem::size_of, ptr, slice};

use windows::Win32::{
    Foundation::HWND,
    Graphics::{Dwm::DwmFlush, Gdi::*},
    UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE},
};

use crate::window::PhysicalDpiContext;

#[derive(Clone, Debug, PartialEq)]
pub struct CapturedBackdrop {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub luminance: f32,
    pub signature: u64,
}

struct TemporaryExcludeGuard {
    hwnd: HWND,
    active: bool,
}

impl TemporaryExcludeGuard {
    fn enter(hwnd: isize, toggle_exclude: bool) -> Self {
        let hwnd = HWND(hwnd as *mut _);
        let active = toggle_exclude
            && !hwnd.is_invalid()
            && unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok();
        if active {
            // Wait one DWM composition frame so GetDC/StretchBlt captures the real
            // desktop behind the island instead of the island's own light/dark surface.
            let _ = unsafe { DwmFlush() };
        }
        Self { hwnd, active }
    }
}

impl Drop for TemporaryExcludeGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = unsafe { SetWindowDisplayAffinity(self.hwnd, WDA_NONE) };
        }
    }
}

pub fn capture_screen_region(
    phys_x: i32,
    phys_y: i32,
    phys_w: i32,
    phys_h: i32,
    downscale: u32,
) -> Option<CapturedBackdrop> {
    capture_screen_region_for_window(0, false, phys_x, phys_y, phys_w, phys_h, downscale)
}

/// Captures a downscaled screen region. When `toggle_exclude` is true (i.e. the
/// window is normally visible in screenshots), temporarily sets
/// `WDA_EXCLUDEFROMCAPTURE` for the duration of `StretchBlt` and restores
/// `WDA_NONE` immediately afterward (matching `wisland/ui/glass.py:190-195`).
pub fn capture_screen_region_for_window(
    hwnd: isize,
    toggle_exclude: bool,
    phys_x: i32,
    phys_y: i32,
    phys_w: i32,
    phys_h: i32,
    downscale: u32,
) -> Option<CapturedBackdrop> {
    if phys_w <= 0 || phys_h <= 0 || downscale == 0 {
        return None;
    }
    let width = (phys_w as u32 / downscale).max(1);
    let height = (phys_h as u32 / downscale).max(1);
    let len = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if len > isize::MAX as usize {
        return None;
    }

    let _dpi = PhysicalDpiContext::enter();
    let _exclude = TemporaryExcludeGuard::enter(hwnd, toggle_exclude);
    let mut resources = CaptureResources::default();
    let mut bits = ptr::null_mut();
    unsafe {
        resources.screen = GetDC(None);
        if resources.screen.is_invalid() {
            return None;
        }
        resources.memory = CreateCompatibleDC(resources.screen);
        if resources.memory.is_invalid() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        resources.bitmap =
            CreateDIBSection(resources.memory, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            return None;
        }
        bits.cast::<u8>().write_bytes(0, len);
        resources.previous = SelectObject(resources.memory, resources.bitmap);
        // COLORONCOLOR is 5x-10x faster than HALFTONE on 1.7M-pixel screen DCs
        // and is visually identical after the 3-pass frosted-glass blur.
        if resources.previous.is_invalid()
            || SetStretchBltMode(resources.memory, COLORONCOLOR) == 0
        {
            return None;
        }
        if !StretchBlt(
            resources.memory,
            0,
            0,
            width as i32,
            height as i32,
            resources.screen,
            phys_x,
            phys_y,
            phys_w,
            phys_h,
            SRCCOPY,
        )
        .as_bool()
            || !GdiFlush().as_bool()
        {
            return None;
        }
        let pixels = slice::from_raw_parts(bits.cast::<u8>(), len);
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(len).ok()?;
        for pixel in pixels.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
        let (luminance, signature) = compute_luminance_and_sig(&rgba);
        Some(CapturedBackdrop {
            width,
            height,
            rgba,
            luminance,
            signature,
        })
    }
}

#[derive(Default)]
struct CaptureResources {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Drop for CaptureResources {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_invalid() {
                SelectObject(self.memory, self.previous);
            }
            if !self.memory.is_invalid() {
                let _ = DeleteDC(self.memory);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
            if !self.screen.is_invalid() {
                ReleaseDC(None, self.screen);
            }
        }
    }
}

/// Returns normalized BT.709 luminance and a 64-bit FNV-1a hash of the RGBA bytes.
pub fn compute_luminance_and_sig(rgba: &[u8]) -> (f32, u64) {
    let mut signature = 0xcbf2_9ce4_8422_2325_u64;
    let mut rgb = [0_u64; 3];
    let (pixels, remainder) = rgba.as_chunks::<4>();
    let count = pixels.len();
    for pixel in pixels {
        rgb[0] += u64::from(pixel[0]);
        rgb[1] += u64::from(pixel[1]);
        rgb[2] += u64::from(pixel[2]);
        for &byte in pixel {
            signature = (signature ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
    }
    for &byte in remainder {
        signature = (signature ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
    }
    let luminance = if count == 0 {
        0.0
    } else {
        ((0.2126 * rgb[0] as f64 + 0.7152 * rgb[1] as f64 + 0.0722 * rgb[2] as f64)
            / (255.0 * count as f64)) as f32
    };
    (luminance, signature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_normalized_luminance() {
        assert_eq!(compute_luminance_and_sig(&[0, 0, 0, 255]).0, 0.0);
        assert_eq!(compute_luminance_and_sig(&[255, 255, 255, 255]).0, 1.0);
        assert_eq!(
            compute_luminance_and_sig(&[128, 128, 128, 255]).0,
            128.0 / 255.0
        );
        assert_eq!(
            compute_luminance_and_sig(&[255, 0, 0, 255, 0, 0, 255, 255]).0,
            (0.2126 + 0.0722) / 2.0
        );
    }

    #[test]
    fn hashes_stably_and_distinguishes_changed_frames() {
        let frame = [128, 128, 128, 255];
        let signature = compute_luminance_and_sig(&frame).1;
        assert_eq!(compute_luminance_and_sig(&frame).1, signature);
        assert_ne!(
            compute_luminance_and_sig(&[128, 129, 128, 255]).1,
            signature
        );
        assert_eq!(
            compute_luminance_and_sig(b"foobar").1,
            0x8594_4171_f739_67e8
        );
    }

    #[test]
    fn rejects_invalid_capture_parameters() {
        assert!(capture_screen_region(0, 0, 0, 10, 1).is_none());
        assert!(capture_screen_region(0, 0, 10, -1, 1).is_none());
        assert!(capture_screen_region(0, 0, 10, 10, 0).is_none());
    }
}

#[cfg(test)]
mod pixel_tests {
    use super::compute_luminance_and_sig;

    #[test]
    fn incomplete_pixel_bytes_affect_only_the_signature() {
        let white = [255; 4];
        let (luminance, sig) = compute_luminance_and_sig(&white);
        assert!((luminance - 1.).abs() < f32::EPSILON);
        for extra in 1..4 {
            let (value, other) = compute_luminance_and_sig(&[255; 7][..4 + extra]);
            assert_eq!(value, luminance);
            assert_ne!(sig, other);
        }
        assert_eq!(compute_luminance_and_sig(&[255; 3]).0, 0.);
    }
}
