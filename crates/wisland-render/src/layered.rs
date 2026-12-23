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

pub(crate) fn blur(pixels: &[u8], width: usize, height: usize, dpi: f32) -> Vec<u8> {
    let mut output = pixels.to_vec();
    blur_in_place(&mut output, width, height, dpi);
    output
}

/// Reuse the captured RGBA buffer as the output of each pair of passes.
/// Invalid dimensions leave the input untouched.
pub fn blur_backdrop_in_place(pixels: &mut [u8], width: usize, height: usize, dpi_scale: f32) {
    let len = width.checked_mul(height).and_then(|n| n.checked_mul(4));
    if pixels.is_empty() || len != Some(pixels.len()) {
        return;
    }
    blur_in_place(pixels, width, height, 96.0 * dpi_scale.max(0.5));
}

// Transpose after each sliding box pass. Specializing the three radii makes
// the divisor constant without changing the rounding of any color channel.
fn blur_in_place(pixels: &mut [u8], width: usize, height: usize, dpi: f32) {
    fn pass<const R: usize>(src: &[[u8; 4]], dst: &mut [[u8; 4]], width: usize) {
        let height = src.len() / width;
        let radius = R;
        let n = (radius * 2 + 1) as u32;
        for (y, row) in src.chunks_exact(width).enumerate() {
            let mut sums = [0u32; 4];
            for i in 0..=radius * 2 {
                let x = i.saturating_sub(radius).min(width - 1);
                for c in 0..4 {
                    sums[c] += u32::from(row[x][c]);
                }
            }
            for x in 0..width {
                let pixel = &mut dst[x * height + y];
                let outgoing = row[x.saturating_sub(radius)];
                let incoming = row[(x + radius + 1).min(width - 1)];
                for c in 0..4 {
                    pixel[c] = ((sums[c] + n / 2) / n) as u8;
                    sums[c] += u32::from(incoming[c]);
                    sums[c] -= u32::from(outgoing[c]);
                }
            }
        }
    }
    fn run<const R: usize>(pixels: &mut [[u8; 4]], width: usize, height: usize) {
        let mut scratch = vec![[0; 4]; pixels.len()];
        for _ in 0..3 {
            pass::<R>(pixels, &mut scratch, width);
            pass::<R>(&scratch, pixels, height);
        }
    }
    let (pixels, _) = pixels.as_chunks_mut::<4>();
    match (1.25 * dpi / 96.).round().clamp(1., 3.) as usize {
        1 => run::<1>(pixels, width, height),
        2 => run::<2>(pixels, width, height),
        3 => run::<3>(pixels, width, height),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{blur, blur_backdrop_in_place};

    #[test]
    fn in_place_blur_matches_clamped_box_filter_on_every_channel() {
        for (w, h) in [(1usize, 1usize), (2, 9), (17, 3), (13, 11)] {
            let input: Vec<_> = (0..w * h * 4).map(|i| (i * 71 + i / 7) as u8).collect();
            for (scale, radius) in [(1., 1usize), (1.5, 2), (2., 3)] {
                let mut expected = input.clone();
                let n = 2 * radius + 1;
                for _ in 0..3 {
                    for horizontal in [true, false] {
                        let src = expected.clone();
                        for (i, byte) in expected.iter_mut().enumerate() {
                            let (x, y) = (i / 4 % w, i / 4 / w);
                            let mut sum = 0;
                            for k in 0..n {
                                let offset = |v: usize, limit: usize| {
                                    (v + k).saturating_sub(radius).min(limit - 1)
                                };
                                let index = if horizontal {
                                    y * w + offset(x, w)
                                } else {
                                    offset(y, h) * w + x
                                };
                                sum += usize::from(src[index * 4 + i % 4]);
                            }
                            *byte = ((sum + radius) / n) as u8;
                        }
                    }
                }
                let mut actual = input.clone();
                blur_backdrop_in_place(&mut actual, w, h, scale);
                assert_eq!(actual, expected, "{w}x{h} scale={scale}");
            }
        }
    }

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
        assert!(result.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }
}
