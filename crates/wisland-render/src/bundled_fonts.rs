use std::cell::RefCell;
use std::sync::Once;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteInMemoryFontFileLoader,
};
use windows::Win32::Graphics::Gdi::AddFontMemResourceEx;
use windows::core::Interface;

struct BundledFont {
    family: &'static str,
    bytes: &'static [u8],
}

const BUNDLED: &[BundledFont] = &[
    BundledFont {
        family: "Pacifico",
        bytes: include_bytes!("../../../assets/fonts/Pacifico-Regular.ttf"),
    },
    BundledFont {
        family: "Sacramento",
        bytes: include_bytes!("../../../assets/fonts/Sacramento-Regular.ttf"),
    },
    BundledFont {
        family: "Caveat",
        bytes: include_bytes!("../../../assets/fonts/Caveat.ttf"),
    },
];

static GDI_ONCE: Once = Once::new();

thread_local! {
    static DWRITE_CACHE: RefCell<Option<(IDWriteInMemoryFontFileLoader, IDWriteFontCollection)>> =
        const { RefCell::new(None) };
}

pub fn canonical_name(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    BUNDLED
        .iter()
        .find(|font| font.family.eq_ignore_ascii_case(trimmed))
        .map(|font| font.family)
}

pub fn is_bundled(name: &str) -> bool {
    canonical_name(name).is_some()
}

/// Register bundled TTF faces into GDI for in-process font preview menus.
pub fn ensure_gdi_registered() {
    GDI_ONCE.call_once(|| {
        for font in BUNDLED {
            let mut installed = 0u32;
            unsafe {
                let _ = AddFontMemResourceEx(
                    font.bytes.as_ptr().cast(),
                    font.bytes.len() as u32,
                    None,
                    // GDI writes the count even though the binding uses *const u32.
                    &raw mut installed,
                );
            }
        }
    });
}

/// Return a DirectWrite font collection containing the embedded font faces.
pub fn dwrite_collection(dwrite: &IDWriteFactory) -> Option<IDWriteFontCollection> {
    DWRITE_CACHE.with(|cache| {
        if let Some((_, collection)) = cache.borrow().as_ref() {
            return Some(collection.clone());
        }
        let built = build_dwrite_collection(dwrite).ok()?;
        let collection = built.1.clone();
        *cache.borrow_mut() = Some(built);
        Some(collection)
    })
}

fn build_dwrite_collection(
    dwrite: &IDWriteFactory,
) -> windows::core::Result<(IDWriteInMemoryFontFileLoader, IDWriteFontCollection)> {
    let factory5: IDWriteFactory5 = dwrite.cast()?;
    let loader = unsafe { factory5.CreateInMemoryFontFileLoader()? };
    unsafe {
        factory5.RegisterFontFileLoader(&loader)?;
    }
    let builder = unsafe { factory5.CreateFontSetBuilder()? };
    for font in BUNDLED {
        let file = unsafe {
            loader.CreateInMemoryFontFileReference(
                dwrite,
                font.bytes.as_ptr().cast(),
                font.bytes.len() as u32,
                None,
            )?
        };
        unsafe {
            builder.AddFontFile(&file)?;
        }
    }
    let font_set = unsafe { builder.CreateFontSet()? };
    let collection1 = unsafe { factory5.CreateFontCollectionFromFontSet(&font_set)? };
    let collection: IDWriteFontCollection = collection1.cast()?;
    Ok((loader, collection))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory};
    use windows::core::PCWSTR;

    #[test]
    fn bundled_cursive_fonts_load_into_directwrite_and_text_formats() {
        ensure_gdi_registered();
        let dwrite: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        let collection = dwrite_collection(&dwrite).expect("bundled DirectWrite collection");
        for name in ["Pacifico", "Sacramento", "Caveat"] {
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let mut index = 0;
            let mut exists = windows::Win32::Foundation::BOOL(0);
            unsafe {
                collection
                    .FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists)
                    .unwrap();
            }
            assert!(
                exists.as_bool(),
                "bundled font missing in DirectWrite: {name}"
            );
            crate::compact::TextFormats::new(&dwrite, name).unwrap();
        }
    }
}
