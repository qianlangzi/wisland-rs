use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use windows::Win32::Foundation::{GENERIC_ACCESS_RIGHTS, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, IWICBitmapSource, IWICImagingFactory, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    IShellItem, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
use windows::core::PCWSTR;
use wisland_core::theme::Rgba;

use crate::brand::{bitmap_from_source, load_image};

#[derive(Default)]
pub(crate) struct HomeImages {
    cover_source: Option<Arc<[u8]>>,
    pub cover: Option<(ID2D1Bitmap1, Rgba)>,
    pub launchers: HashMap<(String, String), Option<ID2D1Bitmap1>>,
    pub clips: HashMap<String, Option<ID2D1Bitmap1>>,
}

impl HomeImages {
    pub fn set_cover(&mut self, ctx: &ID2D1DeviceContext, bytes: Option<Arc<[u8]>>) -> bool {
        if match (&self.cover_source, &bytes) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        } {
            return false;
        }
        self.cover = bytes
            .as_ref()
            .and_then(|bytes| with_wic(|factory| load_image(ctx, factory, bytes)));
        self.cover_source = bytes;
        true
    }

    pub fn set_launchers(&mut self, ctx: &ID2D1DeviceContext, keys: &[(String, String)]) {
        self.launchers.retain(|key, _| keys.contains(key));
        let _ = with_wic(|factory| {
            for (path, icon) in keys {
                self.launchers.entry((path.clone(), icon.clone())).or_insert_with(|| {
                    (!icon.is_empty()).then(|| file_bitmap(ctx, factory, icon)).flatten()
                        .or_else(|| file_bitmap(ctx, factory, path))
                });
            }
            Some(())
        });
    }

    pub fn set_clipboard_images(&mut self, ctx: &ID2D1DeviceContext, paths: &[String]) {
        self.clips.retain(|key, _| paths.contains(key));
        let missing: Vec<&String> = paths
            .iter()
            .filter(|p| !p.is_empty() && !self.clips.contains_key(*p))
            .collect();
        if missing.is_empty() {
            return;
        }
        let _ = with_wic(|factory| {
            for path in missing {
                let bmp = clip_image_bitmap(ctx, factory, path);
                self.clips.insert(path.clone(), bmp);
            }
            Some(())
        });
    }
}

fn clip_image_bitmap(
    ctx: &ID2D1DeviceContext,
    factory: &IWICImagingFactory,
    path: &str,
) -> Option<ID2D1Bitmap1> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let wide: Vec<u16> = path.replace('/', "\\").encode_utf16().chain([0]).collect();
    unsafe {
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_ACCESS_RIGHTS(0x8000_0000),
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        bitmap_from_source(ctx, factory, &IWICBitmapSource::from(frame)).map(|(bmp, _)| bmp)
    }
}

fn with_wic<T>(load: impl FnOnce(&IWICImagingFactory) -> Option<T>) -> Option<T> {
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    unsafe {
        let result = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if result.is_err() && result != RPC_E_CHANGED_MODE {
            return None;
        }
        let _apartment = Apartment(result.is_ok());
        let factory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        load(&factory)
    }
}

fn file_bitmap(ctx: &ID2D1DeviceContext, factory: &IWICImagingFactory, path: &str) -> Option<ID2D1Bitmap1> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let path = path.strip_prefix("appx:").map_or_else(
        || path.to_owned(), |id| format!("shell:AppsFolder\\{id}"),
    );
    let path = if path.starts_with("shell:") || path.contains("://") {
        path
    } else {
        path.replace('/', "\\")
    };
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let ext = Path::new(&path).extension().and_then(|ext| ext.to_str()).unwrap_or_default();
    unsafe {
        if matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "ico" | "bmp" | "webp")
            && let Ok(decoder) = factory.CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_ACCESS_RIGHTS(0x8000_0000),
                WICDecodeMetadataCacheOnLoad,
            )
            && let Ok(frame) = decoder.GetFrame(0)
            && let Some((bitmap, _)) = bitmap_from_source(ctx, factory, &IWICBitmapSource::from(frame))
        {
            return Some(bitmap);
        }
        let mut info = SHFILEINFOW::default();
        let args = SHGFI_ICON | SHGFI_LARGEICON;
        let size = std::mem::size_of_val(&info) as u32;
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
            && let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH)
        {
            SHGetFileInfoW(PCWSTR(name.0), Default::default(), Some(&mut info), size, args);
            windows::Win32::System::Com::CoTaskMemFree(Some(name.0.cast()));
        }
        if info.hIcon.is_invalid() {
            SHGetFileInfoW(PCWSTR(wide.as_ptr()), Default::default(), Some(&mut info), size, args);
        }
        if info.hIcon.is_invalid() {
            return None;
        }
        let source = factory.CreateBitmapFromHICON(info.hIcon);
        let _ = DestroyIcon(info.hIcon);
        let source: IWICBitmapSource = source.ok()?.into();
        bitmap_from_source(ctx, factory, &source).map(|(bitmap, _)| bitmap)
    }
}
