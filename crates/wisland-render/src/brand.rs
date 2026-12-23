use std::{cell::OnceCell, rc::Rc};

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_PROPERTIES1, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_ROUNDED_RECT,
    ID2D1Bitmap1, ID2D1DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeCubic, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use wisland_core::shape::RectF;
use wisland_core::theme::kind_color;

use crate::compact::d2d_color;

const KIND_IMAGES: &[(&str, &[u8])] = &[
    ("wisland", include_bytes!("../../../assets/logo.png")),
    ("qq", include_bytes!("../../../assets/qq.png")),
    ("wechat", include_bytes!("../../../assets/wechat.png")),
    ("mail", include_bytes!("../../../assets/mail.png")),
    ("feishu", include_bytes!("../../../assets/feishu.png")),
    ("dingtalk", include_bytes!("../../../assets/dingtalk.png")),
    ("dsh", include_bytes!("../../../assets/deepseek.png")),
];

#[derive(Clone, Default)]
pub struct BrandIcons {
    // Share on a single GPU device. Each software window gets its own cache.
    ctx: Option<ID2D1DeviceContext>,
    bitmaps: Rc<[OnceCell<Option<ID2D1Bitmap1>>; KIND_IMAGES.len()]>,
}

impl BrandIcons {
    pub fn load(ctx: &ID2D1DeviceContext) -> Self {
        Self {
            ctx: Some(ctx.clone()),
            ..Default::default()
        }
    }

    pub fn get(&self, kind: &str) -> Option<&ID2D1Bitmap1> {
        let ctx = self.ctx.as_ref()?;
        let index = KIND_IMAGES.iter().position(|(name, _)| *name == kind)?;
        self.bitmaps[index]
            .get_or_init(|| {
                crate::home_images::with_wic(|factory| {
                    load_image(ctx, factory, KIND_IMAGES[index].1, 96).map(|(bitmap, _)| bitmap)
                })
            })
            .as_ref()
    }
}

pub(crate) fn load_image(
    ctx: &ID2D1DeviceContext,
    factory: &IWICImagingFactory,
    bytes: &[u8],
    limit: u32,
) -> Option<(ID2D1Bitmap1, wisland_core::theme::Rgba)> {
    unsafe {
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame: IWICBitmapSource = decoder.GetFrame(0).ok()?.into();
        bitmap_from_source(ctx, factory, &frame, limit)
    }
}

pub(crate) fn decode_source_pbgra(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    limit: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let (mut width, mut height) = (0u32, 0u32);
        source.GetSize(&mut width, &mut height).ok()?;
        let largest = width.max(height);
        if width == 0 || height == 0 || largest > 16_384 {
            return None;
        }
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let scaler = factory.CreateBitmapScaler().ok()?;
        let decoded: &IWICBitmapSource = if largest > limit {
            width = (width * limit / largest).max(1);
            height = (height * limit / largest).max(1);
            scaler
                .Initialize(&converter, width, height, WICBitmapInterpolationModeFant)
                .or_else(|_| {
                    scaler.Initialize(&converter, width, height, WICBitmapInterpolationModeCubic)
                })
                .ok()?;
            &scaler
        } else {
            &converter
        };
        let stride = width * 4;
        let mut buf = vec![0u8; (stride * height) as usize];
        decoded
            .CopyPixels(std::ptr::null(), stride, &mut buf)
            .ok()?;
        Some((width, height, buf))
    }
}

pub(crate) fn bitmap_from_pbgra(
    ctx: &ID2D1DeviceContext,
    width: u32,
    height: u32,
    buf: &[u8],
) -> Option<ID2D1Bitmap1> {
    let stride = width.checked_mul(4)?;
    if buf.len() < (stride as usize).checked_mul(height as usize)? {
        return None;
    }
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    unsafe {
        ctx.CreateBitmap(
            D2D_SIZE_U { width, height },
            Some(buf.as_ptr().cast()),
            stride,
            &props,
        )
        .ok()
    }
}

pub(crate) fn bitmap_from_source(
    ctx: &ID2D1DeviceContext,
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    limit: u32,
) -> Option<(ID2D1Bitmap1, wisland_core::theme::Rgba)> {
    let (width, height, buf) = decode_source_pbgra(factory, source, limit)?;
    let tint = cover_color(&buf);
    let bitmap = bitmap_from_pbgra(ctx, width, height, &buf)?;
    Some((bitmap, tint))
}

fn cover_color(bgra: &[u8]) -> wisland_core::theme::Rgba {
    use wisland_core::theme::Rgba;
    // 12-hue-bin weighted accent extraction matching compact.py::extract_accent_color
    let mut bins = [[0.0f64; 4]; 12];
    let mut all = [0.0f64; 4];
    for px in bgra.as_chunks::<4>().0 {
        let a = px[3] as f64 / 255.0;
        if a < 0.2 {
            continue;
        }
        // Un-premultiply PBGRA to straight RGB in [0, 1]
        let r = (px[2] as f64 / 255.0 / a).clamp(0.0, 1.0);
        let g = (px[1] as f64 / 255.0 / a).clamp(0.0, 1.0);
        let b = (px[0] as f64 / 255.0 / a).clamp(0.0, 1.0);
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let v = max_c;
        if !(0.12..=0.97).contains(&v) {
            continue;
        }
        all[0] += r;
        all[1] += g;
        all[2] += b;
        all[3] += 1.0;
        let delta = max_c - min_c;
        let s = if max_c > 1e-6 { delta / max_c } else { 0.0 };
        if delta > 1e-6 && s >= 0.18 {
            let mut h = if (max_c - r).abs() < 1e-9 {
                ((g - b) / delta).rem_euclid(6.0) / 6.0
            } else if (max_c - g).abs() < 1e-9 {
                ((b - r) / delta + 2.0) / 6.0
            } else {
                ((r - g) / delta + 4.0) / 6.0
            };
            if h >= 1.0 {
                h = 0.0;
            }
            let idx = ((h * 12.0) as usize).min(11);
            let w = s * s * (0.35 + 0.65 * v);
            bins[idx][0] += r * w;
            bins[idx][1] += g * w;
            bins[idx][2] += b * w;
            bins[idx][3] += w;
        }
    }
    let best = bins
        .iter()
        .max_by(|a, b| a[3].total_cmp(&b[3]))
        .copied()
        .unwrap_or([0.0; 4]);
    let [r, g, b] = if best[3] > 0.0 {
        [best[0] / best[3], best[1] / best[3], best[2] / best[3]]
    } else if all[3] > 0.0 {
        [all[0] / all[3], all[1] / all[3], all[2] / all[3]]
    } else {
        return Rgba::new(0, 0, 0, 0);
    };
    // Boost saturation & value slightly for luminous glow (home.py:290-291)
    let high = r.max(g).max(b);
    let low = r.min(g).min(b);
    if high - low < 0.001 {
        let gray = (high * 255.0).max(170.0).round() as u8;
        return Rgba::new(gray, gray, gray, 255);
    }
    let value = high.max(170.0 / 255.0);
    let saturation = (1.4 * (high - low) / high + 40.0 / 255.0).min(1.0);
    let out = [r, g, b].map(|v| {
        (value * (1.0 - saturation * (high - v) / (high - low)) * 255.0)
            .clamp(0.0, 255.0)
            .round() as u8
    });
    Rgba::new(out[0], out[1], out[2], 255)
}

/// Paints a brand icon chip matching `wisland/ui/brand.py::paint_icon_chip`:
/// white rounded square (`rgb(250,250,252)`), subtle `rgba(0,0,0,28)` 1px border,
/// and inset PNG icon; falls back to a brand-colored dot when asset is absent.
pub fn paint_kind_icon(
    ctx: &ID2D1DeviceContext,
    brands: &BrandIcons,
    rect: RectF,
    kind: &str,
    alpha: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.01 {
        return;
    }
    if let Some(bmp) = brands.get(kind) {
        let rad = (rect.w * 0.27).max(3.0);
        let inset = (rect.w * 0.09).max(1.5);
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.x,
                top: rect.y,
                right: rect.x + rect.w,
                bottom: rect.y + rect.h,
            },
            radiusX: rad,
            radiusY: rad,
        };
        let bg = D2D1_COLOR_F {
            r: 250.0 / 255.0,
            g: 250.0 / 255.0,
            b: 252.0 / 255.0,
            a,
        };
        let border = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: (28.0 / 255.0) * a,
        };
        let inner = D2D_RECT_F {
            left: rect.x + inset,
            top: rect.y + inset,
            right: rect.x + rect.w - inset,
            bottom: rect.y + rect.h - inset,
        };
        unsafe {
            if let Some(b) = crate::d2d::solid_brush(ctx, &bg) {
                ctx.FillRoundedRectangle(&rr, &b);
            }
            if let Some(b) = crate::d2d::solid_brush(ctx, &border) {
                ctx.DrawRoundedRectangle(&rr, &b, 1.0, None);
            }
            ctx.DrawBitmap(
                bmp,
                Some(&inner),
                a,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
        return;
    }
    // Fallback: brand-colored circle
    let col = d2d_color(kind_color(kind), a);
    let ellipse = D2D1_ELLIPSE {
        point: windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F {
            x: rect.x + rect.w * 0.5,
            y: rect.y + rect.h * 0.5,
        },
        radiusX: rect.w * 0.28,
        radiusY: rect.h * 0.28,
    };
    unsafe {
        if let Some(b) = crate::d2d::solid_brush(ctx, &col) {
            ctx.FillEllipse(&ellipse, &b);
        }
    }
}
