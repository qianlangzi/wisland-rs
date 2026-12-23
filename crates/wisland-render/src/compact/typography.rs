use super::side_caption;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BLACK,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory,
    IDWriteTextFormat,
};
use windows::core::{PCWSTR, w};

#[derive(Clone)]
pub struct TextFormats {
    pub(crate) gradients: std::rc::Rc<std::cell::RefCell<crate::d2d::GradientCache>>,
    pub(super) side_caption: side_caption::SideCaption,
    pub(super) raised_clock: bool,
    pub settings_title: IDWriteTextFormat,
    pub time_bold: IDWriteTextFormat,
    pub nav_bold: IDWriteTextFormat,
    pub home_track: IDWriteTextFormat,
    pub home_number: IDWriteTextFormat,
    pub title_sm: IDWriteTextFormat,
    pub clip_body: IDWriteTextFormat,
    pub body_medium: IDWriteTextFormat,
    pub media_line: IDWriteTextFormat,
    pub media_control: IDWriteTextFormat,
    pub body_sub: IDWriteTextFormat,
    pub label_sm: IDWriteTextFormat,
    pub num_big: IDWriteTextFormat,
    pub temp_hero: IDWriteTextFormat,
    pub weather_sm: IDWriteTextFormat,
    pub weather_md: IDWriteTextFormat,
    pub weather_lg: IDWriteTextFormat,
    pub weather_hero: IDWriteTextFormat,
    pub weather_description: IDWriteTextFormat,
    pub weather_label: IDWriteTextFormat,
    pub weather_number: IDWriteTextFormat,
    pub icon_xs: IDWriteTextFormat,
    pub icon_sm: IDWriteTextFormat,
    pub icon_md: IDWriteTextFormat,
    pub icon_lg: IDWriteTextFormat,
    pub icon_hero: IDWriteTextFormat,
}

/// Use the same font collection as CreateTextFormat, including per-user fonts.
pub struct SystemFonts(windows::Win32::Graphics::DirectWrite::IDWriteFontCollection);

impl SystemFonts {
    pub fn current() -> windows::core::Result<Self> {
        use windows::Win32::Graphics::DirectWrite::{
            DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory,
        };
        crate::bundled_fonts::ensure_gdi_registered();
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        Self::load(&factory, true)
    }

    fn load(factory: &IDWriteFactory, refresh: bool) -> windows::core::Result<Self> {
        let mut fonts = None;
        unsafe { factory.GetSystemFontCollection(&mut fonts, refresh)? };
        fonts.map(Self).ok_or_else(windows::core::Error::from_win32)
    }

    fn index(&self, name: &str) -> Option<u32> {
        if name.is_empty() || name.contains('\0') {
            return None;
        }
        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
        let mut index = 0;
        let mut exists = windows::Win32::Foundation::BOOL(0);
        unsafe {
            self.0
                .FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists)
        }
        .ok()?;
        exists.as_bool().then_some(index)
    }

    // Windows can group the GDI face "Arial Black" under Arial in DirectWrite.
    fn grouped_black(&self, name: &str) -> bool {
        if !name.eq_ignore_ascii_case("Arial Black") || self.index(name).is_some() {
            return false;
        }
        let Some(index) = self.index("Arial") else {
            return false;
        };
        unsafe {
            self.0
                .GetFontFamily(index)
                .and_then(|family| {
                    family.GetFirstMatchingFont(
                        DWRITE_FONT_WEIGHT_BLACK,
                        DWRITE_FONT_STRETCH_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                    )
                })
                .is_ok_and(|font| font.GetWeight() == DWRITE_FONT_WEIGHT_BLACK)
        }
    }

    pub fn contains(&self, name: &str) -> bool {
        crate::bundled_fonts::is_bundled(name)
            || self.index(name).is_some()
            || self.grouped_black(name)
    }
}

impl TextFormats {
    pub fn new(dwrite: &IDWriteFactory, custom_family: &str) -> windows::core::Result<Self> {
        // Only the GDI font picker needs registration. DirectWrite uses its own collection.
        let fonts = SystemFonts::load(dwrite, false).ok();
        let custom = custom_family.trim();
        let bundled = crate::bundled_fonts::canonical_name(custom);
        let bundled_collection =
            bundled.and_then(|_| crate::bundled_fonts::dwrite_collection(dwrite));
        let resolve = |names: &[&'static str], fallback: &'static str| {
            names
                .iter()
                .copied()
                .find(|name| fonts.as_ref().is_some_and(|f| f.contains(name)))
                .unwrap_or(fallback)
        };
        let grouped_black = fonts.as_ref().is_some_and(|f| f.grouped_black(custom));
        let (ui_family, num_family) =
            if let Some(name) = bundled.filter(|_| bundled_collection.is_some()) {
                (name, name)
            } else if grouped_black {
                ("Arial", "Arial")
            } else if fonts.as_ref().is_some_and(|f| f.contains(custom)) {
                (custom, custom)
            } else {
                (
                    resolve(
                        &[
                            "HarmonyOS Sans",
                            "MiSans",
                            "Segoe UI Variable Text",
                            "Microsoft YaHei UI",
                            "Segoe UI",
                        ],
                        "Microsoft YaHei UI",
                    ),
                    resolve(
                        &["HarmonyOS Sans", "Segoe UI Variable Display", "Segoe UI"],
                        "Segoe UI",
                    ),
                )
            };
        let icon_family = resolve(
            &["Segoe Fluent Icons", "Segoe MDL2 Assets"],
            "Segoe MDL2 Assets",
        );
        let make = |family: &str, size: f32, weight| -> windows::core::Result<IDWriteTextFormat> {
            let weight = if grouped_black && family == "Arial" {
                DWRITE_FONT_WEIGHT_BLACK
            } else {
                weight
            };
            let collection = if bundled == Some(family) {
                bundled_collection.as_ref()
            } else {
                None
            };
            let fam_w: Vec<u16> = family.encode_utf16().chain(Some(0)).collect();
            let fmt = unsafe {
                dwrite.CreateTextFormat(
                    PCWSTR(fam_w.as_ptr()),
                    collection,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("zh-CN"),
                )?
            };
            unsafe {
                fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            }
            Ok(fmt)
        };
        let home_track = make(ui_family, 14.0, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let clip_body = make(ui_family, 12.5, DWRITE_FONT_WEIGHT_NORMAL)?;
        unsafe {
            let ellipsis = dwrite.CreateEllipsisTrimmingSign(&home_track)?;
            home_track.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                },
                &ellipsis,
            )?;
            clip_body.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            clip_body.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            let clip_ellipsis = dwrite.CreateEllipsisTrimmingSign(&clip_body)?;
            clip_body.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                },
                &clip_ellipsis,
            )?;
        }
        Ok(Self {
            gradients: Default::default(),
            side_caption: side_caption::SideCaption::new(
                dwrite,
                make(ui_family, 10.5, DWRITE_FONT_WEIGHT_MEDIUM)?,
                make(ui_family, 9.5, DWRITE_FONT_WEIGHT_MEDIUM)?,
            ),
            home_track,
            clip_body,
            home_number: make(num_family, 10.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            raised_clock: grouped_black
                || ["华文琥珀", "STHupo", "Arial Black"]
                    .iter()
                    .any(|family| family.eq_ignore_ascii_case(ui_family)),
            settings_title: make(ui_family, 22.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            time_bold: make(ui_family, 15.0, DWRITE_FONT_WEIGHT_BOLD)?,
            nav_bold: make(ui_family, 12.5, DWRITE_FONT_WEIGHT_BOLD)?,
            title_sm: make(ui_family, 13.5, DWRITE_FONT_WEIGHT_BOLD)?,
            body_medium: make(ui_family, 12.5, DWRITE_FONT_WEIGHT_MEDIUM)?,
            media_line: make(ui_family, 13.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
            media_control: make(icon_family, 14.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            body_sub: make(ui_family, 11.8, DWRITE_FONT_WEIGHT_NORMAL)?,
            label_sm: make(ui_family, 10.8, DWRITE_FONT_WEIGHT_NORMAL)?,
            num_big: make(num_family, 22.0, DWRITE_FONT_WEIGHT_BOLD)?,
            temp_hero: make(num_family, 44.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            weather_sm: make("Segoe UI Symbol", 14.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            weather_md: make("Segoe UI Symbol", 16.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            weather_lg: make("Segoe UI Symbol", 19.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            weather_hero: make("Segoe UI Symbol", 44.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            weather_description: make(ui_family, 14.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
            weather_label: make(ui_family, 11.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            weather_number: make(num_family, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_xs: make(icon_family, 11.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_sm: make(icon_family, 13.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_md: make(icon_family, 15.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_lg: make(icon_family, 18.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_hero: make(icon_family, 42.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        })
    }
}
