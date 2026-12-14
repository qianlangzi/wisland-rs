//! A premultiplied, top-down 32-bit surface for WS_EX_LAYERED windows.
//! The Direct2D DC target implements ID2D1DeviceContext on Windows 11, so
//! both backends can use exactly the same text, paths, effects and controls.
use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
    Graphics::{
        Direct2D::{
            Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
            D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, ID2D1DCRenderTarget,
            ID2D1DeviceContext, ID2D1Factory1,
        },
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        Gdi::*,
    },
    UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow},
};
use windows::core::{Error, Interface, Result};

pub(crate) struct LayeredSurface {
    hwnd: HWND,
    target: ID2D1DCRenderTarget,
    buffer: Buffer,
}

impl LayeredSurface {
    pub fn new(
        factory: &ID2D1Factory1,
        hwnd: isize,
        width: u32,
        height: u32,
    ) -> Result<(Self, ID2D1DeviceContext)> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            ..Default::default()
        };
        let target = unsafe { factory.CreateDCRenderTarget(&props)? };
        let ctx = target.cast()?;
        let buffer = Buffer::bind(&target, width, height)?;
        Ok((
            Self {
                hwnd: HWND(hwnd as *mut _),
                target,
                buffer,
            },
            ctx,
        ))
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        // Only drop the old DC after the new allocation and BindDC succeed.
        self.buffer = Buffer::bind(&self.target, width, height)?;
        Ok(())
    }

    pub fn present(&self) -> Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                None,
                Some(&self.buffer.size),
                self.buffer.dc,
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }
}

#[derive(Default)]
struct Buffer {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    size: SIZE,
}

impl Buffer {
    fn bind(target: &ID2D1DCRenderTarget, width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        let size = SIZE {
            cx: width as i32,
            cy: height as i32,
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut buffer = Self {
                dc: CreateCompatibleDC(None),
                size,
                ..Default::default()
            };
            if buffer.dc.is_invalid() {
                return Err(Error::from_win32());
            }
            let mut bits = std::ptr::null_mut();
            buffer.bitmap = CreateDIBSection(buffer.dc, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            buffer.previous = SelectObject(buffer.dc, buffer.bitmap);
            if buffer.previous.is_invalid() {
                return Err(Error::from_win32());
            }
            target.BindDC(
                buffer.dc,
                &RECT {
                    right: size.cx,
                    bottom: size.cy,
                    ..Default::default()
                },
            )?;
            Ok(buffer)
        }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_invalid() {
                SelectObject(self.dc, self.previous);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

#[cfg(test)]
impl LayeredSurface {
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let mut bitmap = BITMAP::default();
        unsafe {
            assert!(GdiFlush().as_bool());
            let size = size_of::<BITMAP>() as i32;
            assert_eq!(
                GetObjectW(
                    self.buffer.bitmap,
                    size,
                    Some(std::ptr::from_mut(&mut bitmap).cast())
                ),
                size
            );
            assert!(!bitmap.bmBits.is_null());
            assert!(x < self.buffer.size.cx as usize && y < self.buffer.size.cy as usize);
            let offset = y * bitmap.bmWidthBytes as usize + x * 4;
            bitmap
                .bmBits
                .cast::<u8>()
                .add(offset)
                .cast::<[u8; 4]>()
                .read()
        }
    }
}

/// Three separable box passes approximate the glass Gaussian (sigma ~3.5 DIP).
/// Run only on changed, already downsampled pixels. Transposing each pass keeps
/// both directions contiguous and the sliding sum independent of the radius.
pub(crate) fn blur(pixels: &[u8], width: usize, height: usize, dpi: f32) -> Vec<u8> {
    fn pass(src: &[u8], dst: &mut [u8], width: usize, radius: usize) {
        let height = src.len() / (width * 4);
        let n = (radius * 2 + 1) as u32;
        for (y, row) in src.chunks_exact(width * 4).enumerate() {
            let mut sums = [0u32; 4];
            for i in 0..=radius * 2 {
                let x = i.saturating_sub(radius).min(width - 1) * 4;
                for c in 0..4 {
                    sums[c] += u32::from(row[x + c]);
                }
            }
            for x in 0..width {
                let at = (x * height + y) * 4;
                let outgoing = x.saturating_sub(radius) * 4;
                let incoming = (x + radius + 1).min(width - 1) * 4;
                for c in 0..4 {
                    dst[at + c] = ((sums[c] + n / 2) / n) as u8;
                    sums[c] += u32::from(row[incoming + c]);
                    sums[c] -= u32::from(row[outgoing + c]);
                }
            }
        }
    }
    let radius = (1.25 * dpi / 96.).round().clamp(1., 3.) as usize;
    let mut output = vec![0; width * height * 4];
    let mut scratch = vec![0; output.len()];
    pass(pixels, &mut scratch, width, radius);
    pass(&scratch, &mut output, height, radius);
    for _ in 1..3 {
        pass(&output, &mut scratch, width, radius);
        pass(&scratch, &mut output, height, radius);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::blur;

    #[test]
    fn blur_handles_small_edges_preserves_constants_and_softens_transitions() {
        for (w, h) in [(1, 1), (1, 12), (33, 1), (17, 4)] {
            let color = [12, 18, 120, 255].repeat(w * h);
            assert_eq!(blur(&color, w, h, 192.), color);
        }
        let mut pixels = [0, 0, 0, 255].repeat(32);
        pixels[64..].fill(255);
        let result = blur(&pixels, 32, 1, 96.);
        assert_eq!(result[0], 0);
        assert_eq!(result[124], 255);
        assert!(result[60] > 0 && result[60] < result[64] && result[64] < 255);
        assert!(result.chunks_exact(4).all(|p| p[3] == 255));
    }
}
