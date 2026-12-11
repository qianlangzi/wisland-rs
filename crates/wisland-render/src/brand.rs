use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_PROPERTIES1, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_ROUNDED_RECT,
    ID2D1Bitmap1, ID2D1DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::PCWSTR;
use wisland_core::shape::RectF;
use wisland_core::theme::kind_color;

use crate::compact::d2d_color;

const KIND_FILES: &[(&str, &str)] = &[
    ("qq", "qq.png"),
    ("wechat", "wechat.png"),
    ("mail", "mail.png"),
    ("feishu", "feishu.png"),
    ("dingtalk", "dingtalk.png"),
    ("dsh", "deepseek.png"),
];

#[derive(Clone, Default)]
pub struct BrandIcons {
    bitmaps: HashMap<&'static str, ID2D1Bitmap1>,
}

impl BrandIcons {
    pub fn load(ctx: &ID2D1DeviceContext) -> Self {
        let mut bitmaps = HashMap::new();
        let Ok(factory) = (unsafe {
            CoCreateInstance::<_, IWICImagingFactory>(
                &CLSID_WICImagingFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )
        }) else {
            return Self { bitmaps };
        };
        let Some(dir) = find_assets_dir() else {
            return Self { bitmaps };
        };
        for &(kind, file) in KIND_FILES {
            let path = dir.join(file);
            if let Some(bmp) = load_png_bitmap(ctx, &factory, &path) {
                bitmaps.insert(kind, bmp);
            }
        }
        Self { bitmaps }
    }

    pub fn get(&self, kind: &str) -> Option<&ID2D1Bitmap1> {
        self.bitmaps.get(kind)
    }
}

fn find_assets_dir() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(4) {
            let cand = ancestor.join("assets");
            if cand.join("qq.png").exists() {
                return Some(cand);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let cand = cwd.join("assets");
        if cand.join("qq.png").exists() {
            return Some(cand);
        }
    }
    None
}

fn load_png_bitmap(
    ctx: &ID2D1DeviceContext,
    factory: &IWICImagingFactory,
    path: &Path,
) -> Option<ID2D1Bitmap1> {
    if !path.exists() {
        return None;
    }
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe {
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let mut width = 0u32;
        let mut height = 0u32;
        converter.GetSize(&mut width, &mut height).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        let stride = width * 4;
        let mut buf = vec![0u8; (stride * height) as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut buf).ok()?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        ctx.CreateBitmap(
            D2D_SIZE_U { width, height },
            Some(buf.as_ptr().cast()),
            stride,
            &props,
        )
        .ok()
    }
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
            if let Ok(b) = ctx.CreateSolidColorBrush(&bg, None) {
                ctx.FillRoundedRectangle(&rr, &b);
            }
            if let Ok(b) = ctx.CreateSolidColorBrush(&border, None) {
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
        if let Ok(b) = ctx.CreateSolidColorBrush(&col, None) {
            ctx.FillEllipse(&ellipse, &b);
        }
    }
}
