use wisland_core::shape::{Edge, RectF};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1Bitmap1, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_BLACK,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_EMERGENCY_BREAK,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteTextFormat,
};
use windows::core::{PCWSTR, w};

use crate::brand::{BrandIcons, paint_kind_icon};
use crate::home_view::{PetFace, draw_cover_rounded, paint_pet};

#[path = "side_caption.rs"]
mod side_caption;

const BADGE_ICON: f32 = 18.0;
const IDLE_ICON_GAP: f32 = 5.0;
const V_ICON: f32 = 12.0;
const V_ICON_GAP: f32 = 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompactViewMode {
    #[default]
    Clock,
    Pet,
    Media,
    Monitor,
    Activity,
    Volume,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactMonitorView {
    pub down_text: String,
    pub up_text: String,
    pub cpu_pct: u8,
    pub ram_pct: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactDownloadView {
    pub name: String,
    pub speed_text: String,
    pub size_text: String,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompactTimerView {
    pub remaining_s: u32,
    pub progress: f32,
    pub running: bool,
    pub is_break: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ActivityBanner {
    pub glyph: char,
    pub title: String,
    pub sub: String,
    pub accent: Option<Rgba>,
    pub progress: Option<f32>,
}

#[derive(Clone, Debug)]
pub struct CompactRenderState {
    pub mode: CompactViewMode,
    pub switch_from: Option<CompactViewMode>,
    pub switch_progress: f32,
    pub switch_direction: f32,
    pub time_text: String,
    pub weather_glyph: Option<char>,
    pub weather_temp: Option<String>,
    pub media_title: String,
    pub media_artist: String,
    pub media_playing: bool,
    pub can_play_pause: bool,
    pub play_hover: bool,
    pub play_pressed: bool,
    pub lyric_line: Option<String>,
    /// Elapsed playback time and the paging window for the active lyric, in seconds.
    pub lyric_timing: Option<(f32, f32)>,
    pub media_label: String,
    pub previous_label: String,
    pub label_since: f32,
    pub label_width: f32,
    pub quiet: bool,
    pub bars: [f32; 4],
    pub accent: Option<Rgba>,
    pub audio_peak: f32,
    pub volume: f32,
    pub muted: bool,
    pub activity: Option<ActivityBanner>,
    pub timer: Option<CompactTimerView>,
    pub monitor: CompactMonitorView,
    pub download: Option<CompactDownloadView>,
    pub badges: Vec<String>,
    pub anim_time_s: f32,
    pub pet: PetFace,
    pub pet_pressed: bool,
}

impl Default for CompactRenderState {
    fn default() -> Self {
        Self {
            mode: CompactViewMode::Clock,
            switch_from: None,
            switch_progress: 1.0,
            switch_direction: 1.0,
            time_text: "00:00".into(),
            weather_glyph: None,
            weather_temp: None,
            media_title: String::new(),
            media_artist: String::new(),
            media_playing: false,
            can_play_pause: false,
            play_hover: false,
            play_pressed: false,
            lyric_line: None,
            lyric_timing: None,
            media_label: String::new(),
            previous_label: String::new(),
            label_since: 0.,
            label_width: 0.,
            quiet: false,
            bars: [0.; 4],
            accent: None,
            audio_peak: 0.0,
            volume: 0.5,
            muted: false,
            activity: None,
            timer: None,
            monitor: CompactMonitorView::default(),
            download: None,
            badges: Vec::new(),
            anim_time_s: 0.0,
            pet: PetFace::default(),
            pet_pressed: false,
        }
    }
}

impl CompactRenderState {
    pub fn pet_center(&self, body: RectF, edge: Edge) -> wisland_core::shape::PointF {
        let mut center = body.center();
        if edge.is_horizontal() {
            center.x -= self.pet_badge_width() * 0.5;
        } else {
            center.y = body.y + 44.0;
        }
        center
    }

    fn pet_badge_width(&self) -> f32 {
        let n = self.badges.len().min(6) as f32;
        if n == 0. { 0. } else { n * BADGE_ICON + (n - 1.0) * IDLE_ICON_GAP + 14.0 }
    }

    /// Interactive face zone inside the compact Pet capsule.
    /// Hovering or clicking the face interacts with the pet (gaze/mood/squish/tap),
    /// while the left/right (or top/bottom) margins remain available to expand the island.
    pub fn in_pet_zone(&self, body: RectF, edge: Edge, point: wisland_core::shape::PointF) -> bool {
        let depth = if edge.is_horizontal() { body.h } else { body.w };
        if self.mode != CompactViewMode::Pet || self.switch_from.is_some() || depth <= 18.0 {
            return false;
        }
        let center = self.pet_center(body, edge);
        if edge.is_horizontal() {
            let right_limit = body.x + body.w - self.pet_badge_width() - 8.0;
            let left = (center.x - 32.0).max(body.x + 24.0);
            let right = (center.x + 32.0).min(right_limit - 16.0);
            right > left
                && (left..=right).contains(&point.x)
                && (body.y - 6.0..=body.y + body.h + 6.0).contains(&point.y)
        } else {
            let top = (center.y - 22.0).max(body.y + 18.0);
            let bottom = (center.y + 22.0).min(body.y + body.h - 22.0);
            bottom > top
                && (body.x - 6.0..=body.x + body.w + 6.0).contains(&point.x)
                && (top..=bottom).contains(&point.y)
        }
    }

    /// Non-expanding hit zone around the capsule play/pause control.
    /// Active for the entire media capsule (playing, paused, or output-only)
    /// so hovering or clicking the control area never triggers island expansion.
    pub fn in_play_zone(&self, body: RectF, edge: Edge, point: wisland_core::shape::PointF) -> bool {
        let depth = if edge.is_horizontal() { body.h } else { body.w };
        if self.mode != CompactViewMode::Media || self.media_title.is_empty() || depth <= 18.0 {
            return false;
        }
        let rect = self.media_play_rect(body, edge);
        let (left, right, top, bottom) = if edge.is_horizontal() {
            let right = if self.badges.is_empty() && self.timer.is_none() && self.download.is_none() {
                (rect.x + rect.w + 8.0).max(body.x + body.w)
            } else {
                // Stop before the notification badges, timer ring, or download pill to the right of the play button.
                rect.x + rect.w + 2.0
            };
            (rect.x - 6.0, right, rect.y - 8.0, rect.y + rect.h + 8.0)
        } else {
            let bottom = if self.badges.is_empty() {
                (rect.y + rect.h + 8.0).max(body.y + body.h)
            } else {
                // Stop before the vertical notification badge column rendered below the play button.
                rect.y + rect.h + 2.0
            };
            (rect.x - 8.0, rect.x + rect.w + 8.0, rect.y - 6.0, bottom)
        };
        (left..=right).contains(&point.x) && (top..=bottom).contains(&point.y)
    }

    pub fn hit_play(&self, body: RectF, edge: Edge, point: wisland_core::shape::PointF) -> bool {
        self.can_play_pause && self.switch_from.is_none() && self.in_play_zone(body, edge, point)
    }

    fn side_extra_horizontal(&self) -> f32 {
        if self.timer.is_some() {
            return match self.mode {
                CompactViewMode::Media => 28.0,
                CompactViewMode::Clock | CompactViewMode::Pet | CompactViewMode::Monitor => 66.0,
                CompactViewMode::Volume | CompactViewMode::Activity => 0.0,
            };
        }
        if self.download.is_some() {
            return match self.mode {
                CompactViewMode::Media | CompactViewMode::Clock | CompactViewMode::Pet => 66.0,
                CompactViewMode::Monitor | CompactViewMode::Volume | CompactViewMode::Activity => 0.0,
            };
        }
        0.0
    }

    pub fn media_play_rect(&self, body: RectF, edge: Edge) -> RectF {
        if edge.is_horizontal() {
            let count = self.badges.len().min(6) as f32;
            let badges = if count > 0.0 {
                count * BADGE_ICON + (count - 1.0) * IDLE_ICON_GAP + 8.0
            } else {
                0.0
            };
            let side_w = if self.timer.is_some() {
                28.0
            } else if self.download.is_some() {
                66.0
            } else {
                0.0
            };
            RectF {
                x: body.x + body.w - 36.0 - badges - side_w,
                y: body.center().y - 14.0,
                w: 28.0,
                h: 28.0,
            }
        } else {
            RectF {
                x: body.center().x - 14.0,
                y: body.y + 95.0,
                w: 28.0,
                h: 28.0,
            }
        }
    }

    /// Returns the horizontal compact pill `(width, height)` matching `wisland/ui/compact.py`.
    pub fn size_hint(&self) -> (f32, f32) {
        self.size_hint_for_edge(Edge::Top)
    }

    /// Returns the compact pill `(width, height)` for horizontal (`Top`/`Bottom`) or vertical
    /// (`Left`/`Right`) edge docking, matching `wisland/ui/compact.py::size_hint`.
    pub fn size_hint_for_edge(&self, edge: Edge) -> (f32, f32) {
        let nb = self.badges.len().min(6) as f32;
        if matches!(edge, Edge::Left | Edge::Right) {
            let strip = if nb > 0.0 {
                nb * V_ICON + (nb - 1.0) * V_ICON_GAP
            } else {
                0.0
            };
            let extra = if strip > 0.0 { strip + 12.0 } else { 0.0 };
            return match self.mode {
                CompactViewMode::Volume => (44.0, 140.0),
                CompactViewMode::Activity => {
                    let has_sub = self.activity.as_ref().is_some_and(|a| !a.sub.is_empty());
                    if has_sub {
                        (80.0, 138.0)
                    } else {
                        (72.0, 116.0)
                    }
                }
                CompactViewMode::Media => {
                    if !self.media_playing && self.media_title.is_empty() {
                        (52.0, 96.0 + extra)
                    } else {
                        (58.0, 150.0 + extra)
                    }
                }
                CompactViewMode::Pet => (50.0, 100.0 + extra),
                CompactViewMode::Monitor => (52.0, 128.0 + extra),
                CompactViewMode::Clock => {
                    let h = if self.weather_temp.is_some() {
                        (18.0 + 5.0 + strip + 5.0 + 14.0 + 10.0).max(100.0)
                    } else {
                        (18.0 + 5.0 + strip + 10.0).max(86.0)
                    };
                    (42.0, h)
                }
            };
        }

        let badge_extra = if nb > 0.0 {
            nb * BADGE_ICON + (nb - 1.0) * IDLE_ICON_GAP + 12.0
        } else {
            0.0
        };
        let timer_extra = self.side_extra_horizontal();
        match self.mode {
            CompactViewMode::Volume => (260.0, 40.0),
            CompactViewMode::Monitor => (284.0 + badge_extra + timer_extra, 34.0),
            CompactViewMode::Activity => {
                let chars = self
                    .activity
                    .as_ref()
                    .map(|a| a.title.chars().count() + a.sub.chars().count())
                    .unwrap_or(8) as f32;
                ((120.0 + chars * 11.0).clamp(220.0, 460.0), 40.0)
            }
            CompactViewMode::Media => {
                if !self.media_playing && self.media_title.is_empty() {
                    (190.0 + timer_extra, 36.0)
                } else if let Some(line) = &self.lyric_line {
                    let width = if self.label_width > 0. {
                        self.label_width
                    } else {
                        line.chars().count() as f32 * 13.
                    };
                    let est = (136.0 + width).clamp(300.0, 440.0);
                    (est + badge_extra + timer_extra, 36.0)
                } else {
                    (334.0 + badge_extra + timer_extra, 36.0)
                }
            }
            CompactViewMode::Pet => (150.0 + badge_extra + timer_extra, 34.0),
            CompactViewMode::Clock => {
                let base = if self.weather_temp.is_some() {
                    214.0
                } else {
                    150.0
                };
                (base + badge_extra + timer_extra, 34.0)
            }
        }
    }
}

#[derive(Clone)]
pub struct TextFormats {
    pub(crate) gradients: std::rc::Rc<std::cell::RefCell<crate::d2d::GradientCache>>,
    side_caption: side_caption::SideCaption,
    raised_clock: bool,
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
        use windows::Win32::Graphics::DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory};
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
        unsafe { self.0.FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists) }.ok()?;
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
            self.0.GetFontFamily(index)
                .and_then(|family| family.GetFirstMatchingFont(
                    DWRITE_FONT_WEIGHT_BLACK, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                ))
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
        let bundled_collection = bundled
            .and_then(|_| crate::bundled_fonts::dwrite_collection(dwrite));
        let resolve = |names: &[&'static str], fallback: &'static str| {
            names.iter().copied().find(|name| fonts.as_ref().is_some_and(|f| f.contains(name)))
                .unwrap_or(fallback)
        };
        let grouped_black = fonts.as_ref().is_some_and(|f| f.grouped_black(custom));
        let (ui_family, num_family) = if let Some(name) = bundled.filter(|_| bundled_collection.is_some()) {
            (name, name)
        } else if grouped_black {
            ("Arial", "Arial")
        } else if fonts.as_ref().is_some_and(|f| f.contains(custom)) {
            (custom, custom)
        } else {
            (
                resolve(
                    &["HarmonyOS Sans", "MiSans", "Segoe UI Variable Text", "Microsoft YaHei UI", "Segoe UI"],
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
            home_track.SetTrimming(&DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            }, &ellipsis)?;
            clip_body.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            clip_body.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            let clip_ellipsis = dwrite.CreateEllipsisTrimmingSign(&clip_body)?;
            clip_body.SetTrimming(&DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            }, &clip_ellipsis)?;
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
            raised_clock: grouped_black || ["华文琥珀", "STHupo", "Arial Black"]
                .iter().any(|family| family.eq_ignore_ascii_case(ui_family)),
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

pub(crate) fn d2d_color(c: Rgba, alpha_mul: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: (c.a as f32 / 255.0) * alpha_mul.clamp(0.0, 1.0),
    }
}

fn draw_text(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    color: D2D1_COLOR_F,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) {
    if text.is_empty() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let _ = fmt.SetTextAlignment(align);
        if let Some(brush) = crate::d2d::solid_brush(ctx, &color) {
            ctx.DrawText(
                &wide,
                fmt,
                &rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

fn draw_clock(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    time: &str,
    rect: D2D_RECT_F,
    color: D2D1_COLOR_F,
    vertical: bool,
) {
    let (font, align) = if vertical {
        (&formats.nav_bold, DWRITE_TEXT_ALIGNMENT_CENTER)
    } else {
        (&formats.time_bold, DWRITE_TEXT_ALIGNMENT_LEADING)
    };
    // A short, stepped extrusion on the display digits only, keeping body text crisp.
    if formats.raised_clock {
        let shade = if color.r + color.g + color.b < 0.6 {
            Rgba::rgb(0x71819A)
        } else {
            Rgba::rgb(0x17223C)
        };
        for offset in [1.5, 0.75] {
            let layer = D2D_RECT_F {
                left: rect.left + offset,
                top: rect.top + offset,
                right: rect.right + offset,
                bottom: rect.bottom + offset,
            };
            draw_text(ctx, font, time, layer, d2d_color(shade, color.a * 0.65), align);
        }
    }
    draw_text(ctx, font, time, rect, color, align);
}

/// Renders the Wisland compact pill content (Clock / Pet / Media / Volume / Activity)
/// directly onto the Direct2D GPU context with DirectWrite typography and brand icon chips.
#[allow(clippy::too_many_arguments)]
pub fn paint_compact(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    brands: &BrandIcons,
    cover: Option<&ID2D1Bitmap1>,
    body: RectF,
    palette: &Palette,
    state: &CompactRenderState,
    edge: Edge,
    alpha: f32,
) {
    let progress = state.switch_progress.clamp(0.0, 1.0);
    if let Some(mode) = state.switch_from
        && progress < 1.0
        && mode != state.mode
    {
        let clip = D2D_RECT_F {
            left: body.x,
            top: body.y,
            right: body.x + body.w,
            bottom: body.y + body.h,
        };
        let distance = (if edge.is_horizontal() { body.h } else { body.w }).min(48.0)
            * 0.65
            * state.switch_direction;
        let shift = |movement: f32| {
            if edge.is_horizontal() {
                RectF {
                    y: body.y + movement,
                    ..body
                }
            } else {
                RectF {
                    x: body.x + movement,
                    ..body
                }
            }
        };
        let mut previous = state.clone();
        previous.mode = mode;
        unsafe {
            ctx.PushAxisAlignedClip(
                &clip,
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }
        paint_compact_body(
            ctx,
            formats,
            brands,
            cover,
            shift(progress * distance),
            palette,
            &previous,
            edge,
            alpha * (1.0 - progress),
        );
        paint_compact_body(
            ctx,
            formats,
            brands,
            cover,
            shift(-(1.0 - progress) * distance),
            palette,
            state,
            edge,
            alpha * progress,
        );
        unsafe {
            ctx.PopAxisAlignedClip();
        }
    } else {
        paint_compact_body(ctx, formats, brands, cover, body, palette, state, edge, alpha);
    }
}

fn paint_compact_body(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    brands: &BrandIcons,
    cover: Option<&ID2D1Bitmap1>,
    body: RectF,
    palette: &Palette,
    state: &CompactRenderState,
    edge: Edge,
    alpha: f32,
) {
    if alpha <= 0.01 || body.w < 32.0 || body.h < 22.0 {
        return;
    }
    if matches!(edge, Edge::Left | Edge::Right) {
        paint_compact_vertical(ctx, formats, brands, cover, body, palette, state, edge, alpha);
        return;
    }

    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);

    match state.mode {
        CompactViewMode::Clock => {
            // Left: bold HH:MM
            draw_clock(
                ctx,
                formats,
                &state.time_text,
                D2D_RECT_F {
                    left: body.x + 18.0,
                    top: body.y,
                    right: body.x + 84.0,
                    bottom: body.y + body.h,
                },
                text1,
                false,
            );

            // Center: unread notification source brand chips
            let side_w = if state.timer.is_some() || state.download.is_some() {
                66.0
            } else {
                0.0
            };
            let right_w = side_w
                + if state.weather_temp.is_some() {
                    72.0
                } else {
                    14.0
                };
            paint_badges(
                ctx,
                brands,
                RectF {
                    x: body.x + 74.0,
                    y: body.y,
                    w: (body.w - 74.0 - right_w).max(0.0),
                    h: body.h,
                },
                &state.badges,
                alpha,
            );

            // Right: weather glyph + temperature
            if let Some(temp) = &state.weather_temp {
                let g = state.weather_glyph.unwrap_or(Glyphs::CLOUD);
                let g_str = g.to_string();
                draw_text(
                    ctx,
                    &formats.icon_sm,
                    &g_str,
                    D2D_RECT_F {
                        left: body.x + body.w - 64.0 - side_w,
                        top: body.y,
                        right: body.x + body.w - 44.0 - side_w,
                        bottom: body.y + body.h,
                    },
                    text2,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
                draw_text(
                    ctx,
                    &formats.body_medium,
                    temp,
                    D2D_RECT_F {
                        left: body.x + body.w - 44.0 - side_w,
                        top: body.y,
                        right: body.x + body.w - 16.0 - side_w,
                        bottom: body.y + body.h,
                    },
                    text1,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                );
            }
            if let Some(timer) = &state.timer {
                paint_compact_timer_pill(
                    ctx,
                    formats,
                    timer,
                    body.x + body.w - 70.0,
                    body.y + body.h * 0.5,
                    true,
                    palette,
                    alpha,
                );
            } else if let Some(dl) = &state.download {
                paint_compact_download_pill(
                    ctx,
                    formats,
                    dl,
                    body.x + body.w - 72.0,
                    body.y + body.h * 0.5,
                    palette,
                    alpha,
                );
            }
        }
        CompactViewMode::Pet => {
            let badge_w = state.pet_badge_width();
            let mut center = state.pet_center(body, edge);
            let scale = (body.h / 36.).min(1.0);
            if state.pet.pack_frame.is_none() {
                center.y -= 1.5 * scale;
            }
            let pet_bounds = if badge_w > 0.0 {
                RectF {
                    x: body.x,
                    y: body.y,
                    w: (body.w - badge_w - 6.0).max(0.0),
                    h: body.h,
                }
            } else {
                body
            };
            let radius = if badge_w > 0.0 { 12.0 } else { 0.0 };
            paint_pet(ctx, formats, center, pet_bounds, radius, palette, state.pet, scale, alpha);
            if badge_w > 0.0 {
                paint_badges(
                    ctx,
                    brands,
                    RectF {
                        x: body.x + body.w - badge_w - 6.0,
                        y: body.y,
                        w: badge_w,
                        h: body.h,
                    },
                    &state.badges,
                    alpha,
                );
            }
        }
        CompactViewMode::Media => {
            if !state.media_playing && state.media_title.is_empty() {
                draw_text(
                    ctx,
                    &formats.icon_sm,
                    &Glyphs::MUSIC.to_string(),
                    D2D_RECT_F {
                        left: body.x + 16.0,
                        top: body.y,
                        right: body.x + 36.0,
                        bottom: body.y + body.h,
                    },
                    text2,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
                draw_text(
                    ctx,
                    &formats.body_medium,
                    "未在播放",
                    D2D_RECT_F {
                        left: body.x + 40.0,
                        top: body.y,
                        right: body.x + body.w - 16.0,
                        bottom: body.y + body.h,
                    },
                    text2,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                return;
            }

            // Left: rounded album cover (or soft rounded music note chip) matching compact.py
            let cover_rect = RectF {
                x: body.x + 10.0,
                y: body.y + (body.h - 26.0) * 0.5,
                w: 26.0,
                h: 26.0,
            };
            if let Some(bmp) = cover {
                draw_cover_rounded(ctx, bmp, cover_rect, 7.0, alpha);
            } else {
                let chip_r = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cover_rect.x,
                        top: cover_rect.y,
                        right: cover_rect.x + cover_rect.w,
                        bottom: cover_rect.y + cover_rect.h,
                    },
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                let chip_bg = d2d_color(palette.card, (1.4 * alpha).min(1.0));
                unsafe {
                    if let Some(b) = crate::d2d::solid_brush(ctx, &chip_bg) {
                        ctx.FillRoundedRectangle(&chip_r, &b);
                    }
                }
                draw_text(
                    ctx,
                    &formats.icon_sm,
                    &Glyphs::MUSIC.to_string(),
                    chip_r.rect,
                    d2d_color(palette.text, 0.85 * alpha),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }

            let nb = state.badges.len().min(6) as f32;
            let badge_w = if nb > 0.0 {
                nb * BADGE_ICON + (nb - 1.0) * IDLE_ICON_GAP + 8.0
            } else {
                0.0
            };
            let side_w = if state.timer.is_some() {
                28.0
            } else if state.download.is_some() {
                66.0
            } else {
                0.0
            };

            let label_bounds = D2D_RECT_F {
                left: cover_rect.x + cover_rect.w + 10.,
                top: body.y,
                right: body.x + body.w - 78. - badge_w - side_w,
                bottom: body.y + body.h,
            };
            paint_media_label(ctx, formats, state, label_bounds, text1);

            // Right: 4-bar live WASAPI equalizer + play/pause glyph + optional timer ring / download pill + optional badges
            let eq_x = body.x + body.w - 68.0 - badge_w - side_w;
            paint_equalizer(
                ctx,
                eq_x,
                body.y + body.h * 0.5,
                &state.bars,
                bar_color(state, palette, alpha),
            );
            paint_play_control(ctx,formats,state,state.media_play_rect(body,Edge::Top),palette,alpha);
            if let Some(timer) = &state.timer {
                paint_compact_timer_pill(
                    ctx,
                    formats,
                    timer,
                    body.x + body.w - badge_w - 28.0,
                    body.y + body.h * 0.5,
                    false,
                    palette,
                    alpha,
                );
            } else if let Some(dl) = &state.download {
                paint_compact_download_pill(
                    ctx,
                    formats,
                    dl,
                    body.x + body.w - badge_w - 70.0,
                    body.y + body.h * 0.5,
                    palette,
                    alpha,
                );
            }
            if badge_w > 0.0 {
                paint_badges(
                    ctx,
                    brands,
                    RectF {
                        x: body.x + body.w - badge_w - 8.0,
                        y: body.y,
                        w: badge_w,
                        h: body.h,
                    },
                    &state.badges,
                    alpha,
                );
            }
        }
        CompactViewMode::Monitor => {
            let m = &state.monitor;
            let down = if m.down_text.is_empty() { "↓0K" } else { m.down_text.as_str() };
            let up = if m.up_text.is_empty() { "↑0K" } else { m.up_text.as_str() };
            let down_col = d2d_color(Rgba::rgb(0x30D158), alpha);
            let up_col = d2d_color(Rgba::rgb(0x64D2FF), alpha);
            let cpu_col = if m.cpu_pct >= 80 {
                d2d_color(Rgba::rgb(0xFF9F0A), alpha)
            } else {
                text1
            };
            let ram_col = if m.ram_pct >= 85 {
                d2d_color(Rgba::rgb(0xFF9F0A), alpha)
            } else {
                text2
            };
            draw_text(
                ctx,
                &formats.label_sm,
                down,
                D2D_RECT_F {
                    left: body.x + 14.0,
                    top: body.y,
                    right: body.x + 74.0,
                    bottom: body.y + body.h,
                },
                down_col,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            draw_text(
                ctx,
                &formats.label_sm,
                up,
                D2D_RECT_F {
                    left: body.x + 74.0,
                    top: body.y,
                    right: body.x + 132.0,
                    bottom: body.y + body.h,
                },
                up_col,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            let cpu_s = format!("CPU {}%", m.cpu_pct);
            let ram_s = format!("RAM {}%", m.ram_pct);
            draw_text(
                ctx,
                &formats.label_sm,
                &cpu_s,
                D2D_RECT_F {
                    left: body.x + 138.0,
                    top: body.y,
                    right: body.x + 206.0,
                    bottom: body.y + body.h,
                },
                cpu_col,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            draw_text(
                ctx,
                &formats.label_sm,
                &ram_s,
                D2D_RECT_F {
                    left: body.x + 206.0,
                    top: body.y,
                    right: body.x + 274.0,
                    bottom: body.y + body.h,
                },
                ram_col,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
            if let Some(timer) = &state.timer {
                paint_compact_timer_pill(
                    ctx,
                    formats,
                    timer,
                    body.x + body.w - 70.0,
                    body.y + body.h * 0.5,
                    true,
                    palette,
                    alpha,
                );
            }
        }
        CompactViewMode::Volume => {
            let icon = if state.muted || state.volume <= 0.001 {
                Glyphs::MUTE
            } else if state.volume < 0.4 {
                Glyphs::VOLUME_LOW
            } else {
                Glyphs::VOLUME
            };
            draw_text(
                ctx,
                &formats.icon_md,
                &icon.to_string(),
                D2D_RECT_F {
                    left: body.x + 14.0,
                    top: body.y,
                    right: body.x + 36.0,
                    bottom: body.y + body.h,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );

            let bar_x = body.x + 44.0;
            let bar_w = (body.w - 98.0).max(40.0);
            let bar_y = body.y + (body.h - 5.0) * 0.5;
            let track = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bar_x,
                    top: bar_y,
                    right: bar_x + bar_w,
                    bottom: bar_y + 5.0,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            };
            let fill_w = bar_w
                * if state.muted {
                    0.0
                } else {
                    state.volume.clamp(0.0, 1.0)
                };
            let fill = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bar_x,
                    top: bar_y,
                    right: bar_x + fill_w.max(0.0),
                    bottom: bar_y + 5.0,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            };
            unsafe {
                if let Some(tb) = crate::d2d::solid_brush(ctx, &d2d_color(palette.track, alpha)) {
                    ctx.FillRoundedRectangle(&track, &tb);
                }
                if fill_w > 1.0 {
                    if let Some(fb) = crate::d2d::solid_brush(ctx, &d2d_color(palette.fill, alpha))
                    {
                        ctx.FillRoundedRectangle(&fill, &fb);
                    }
                }
            }
            let pct = if state.muted {
                "静音".to_string()
            } else {
                format!("{}%", (state.volume.clamp(0.0, 1.0) * 100.0).round() as u32)
            };
            draw_text(
                ctx,
                &formats.body_sub,
                &pct,
                D2D_RECT_F {
                    left: body.x + body.w - 48.0,
                    top: body.y,
                    right: body.x + body.w - 14.0,
                    bottom: body.y + body.h,
                },
                text2,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        }
        CompactViewMode::Activity => {
            if let Some(act) = &state.activity {
                let acc = act.accent.unwrap_or(palette.on);
                draw_text(
                    ctx,
                    &formats.icon_md,
                    &act.glyph.to_string(),
                    D2D_RECT_F {
                        left: body.x + 14.0,
                        top: body.y,
                        right: body.x + 36.0,
                        bottom: body.y + body.h,
                    },
                    d2d_color(acc, alpha),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
                if let Some(progress) = act.progress {
                    let frac = progress.clamp(0.0, 1.0);
                    let pct_w = if act.sub.is_empty() { 0.0 } else { 38.0 };
                    let bar_w = 56.0_f32.min((body.w - 120.0 - pct_w).max(28.0));
                    let bar_right = body.x + body.w - 14.0 - pct_w;
                    let bar_left = (bar_right - bar_w).max(body.x + 104.0);
                    let bar_h = 5.0;
                    let bar_y = body.y + (body.h - bar_h) * 0.5;
                    draw_text(
                        ctx,
                        &formats.body_medium,
                        &act.title,
                        D2D_RECT_F {
                            left: body.x + 40.0,
                            top: body.y,
                            right: (bar_left - 8.0).max(body.x + 48.0),
                            bottom: body.y + body.h,
                        },
                        text1,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                    let track_rect = RectF {
                        x: bar_left,
                        y: bar_y,
                        w: (bar_right - bar_left).max(8.0),
                        h: bar_h,
                    };
                    crate::expanded::fill_rounded(
                        ctx,
                        track_rect,
                        2.5,
                        d2d_color(palette.track, alpha),
                    );
                    if frac > 0.01 {
                        crate::expanded::fill_rounded(
                            ctx,
                            RectF {
                                w: (track_rect.w * frac).max(5.0),
                                ..track_rect
                            },
                            2.5,
                            d2d_color(acc, alpha),
                        );
                    }
                    if !act.sub.is_empty() {
                        draw_text(
                            ctx,
                            &formats.label_sm,
                            &act.sub,
                            D2D_RECT_F {
                                left: bar_right + 4.0,
                                top: body.y,
                                right: body.x + body.w - 12.0,
                                bottom: body.y + body.h,
                            },
                            text2,
                            DWRITE_TEXT_ALIGNMENT_TRAILING,
                        );
                    }
                } else {
                    let combined = if act.sub.is_empty() {
                        act.title.clone()
                    } else {
                        format!("{}  {}", act.title, act.sub)
                    };
                    draw_text(
                        ctx,
                        &formats.body_medium,
                        &combined,
                        D2D_RECT_F {
                            left: body.x + 40.0,
                            top: body.y,
                            right: body.x + body.w - 14.0,
                            bottom: body.y + body.h,
                        },
                        text1,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                }
            }
        }
    }
}

fn paint_compact_timer_pill(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    timer: &CompactTimerView,
    x: f32,
    cy: f32,
    show_clock: bool,
    palette: &Palette,
    alpha: f32,
) {
    let accent = if !timer.running {
        Rgba::rgb(0x8e8e93)
    } else if timer.is_break {
        Rgba::rgb(0x30d158)
    } else {
        Rgba::rgb(0xff9f0a)
    };
    let r = 9.0_f32;
    let cx = x + r + 2.0;
    paint_timer_ring(ctx, cx, cy, r, timer.progress, accent, palette, alpha);
    if show_clock {
        let hrs = timer.remaining_s / 3600;
        let mins = (timer.remaining_s % 3600) / 60;
        let secs = timer.remaining_s % 60;
        let label = if hrs > 0 {
            format!("{hrs}:{mins:02}:{secs:02}")
        } else {
            format!("{mins:02}:{secs:02}")
        };
        draw_text(
            ctx,
            &formats.label_sm,
            &label,
            D2D_RECT_F {
                left: cx + r + 4.0,
                top: cy - 10.0,
                right: cx + r + 52.0,
                bottom: cy + 10.0,
            },
            d2d_color(palette.text, alpha),
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    } else {
        let label = if timer.remaining_s < 60 {
            format!("{}", timer.remaining_s)
        } else {
            format!("{}", timer.remaining_s.div_ceil(60).min(99))
        };
        draw_text(
            ctx,
            &formats.home_number,
            &label,
            D2D_RECT_F {
                left: cx - r,
                top: cy - r,
                right: cx + r,
                bottom: cy + r,
            },
            d2d_color(palette.text, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}

fn paint_compact_download_pill(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    dl: &CompactDownloadView,
    x: f32,
    cy: f32,
    palette: &Palette,
    alpha: f32,
) {
    let pill = RectF {
        x,
        y: cy - 10.5,
        w: 62.0,
        h: 21.0,
    };
    let accent = Rgba::rgb(0x30D158);
    crate::expanded::fill_rounded(ctx, pill, 10.5, d2d_color(accent, 0.20 * alpha));
    let label = if dl.speed_text.is_empty() {
        "↓下载".to_string()
    } else {
        format!("↓{}", dl.speed_text)
    };
    draw_text(
        ctx,
        &formats.label_sm,
        &label,
        D2D_RECT_F {
            left: pill.x + 2.0,
            top: pill.y,
            right: pill.x + pill.w - 2.0,
            bottom: pill.y + pill.h,
        },
        d2d_color(palette.text, alpha),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
}

pub(crate) fn paint_timer_ring(
    ctx: &ID2D1DeviceContext,
    cx: f32,
    cy: f32,
    radius: f32,
    progress: f32,
    accent: Rgba,
    palette: &Palette,
    alpha: f32,
) {
    let track = d2d_color(palette.track, alpha);
    let fg = d2d_color(accent, alpha);
    let ellipse = D2D1_ELLIPSE {
        point: D2D_POINT_2F { x: cx, y: cy },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Some(brush) = crate::d2d::solid_brush(ctx, &track) {
            ctx.DrawEllipse(&ellipse, &brush, 2.2, None);
        }
        let frac = progress.clamp(0.0, 1.0);
        if frac <= 0.01 {
            return;
        }
        if frac >= 0.995 {
            if let Some(brush) = crate::d2d::solid_brush(ctx, &fg) {
                ctx.DrawEllipse(&ellipse, &brush, 2.2, None);
            }
            return;
        }
        // Approximate circular arc with short polyline segments (zero factory allocation overhead).
        let steps = ((frac * 28.0).ceil() as usize).max(3);
        let start = -std::f32::consts::FRAC_PI_2;
        let sweep = frac * std::f32::consts::TAU;
        if let Some(brush) = crate::d2d::solid_brush(ctx, &fg) {
            let mut prev = D2D_POINT_2F {
                x: cx + radius * start.cos(),
                y: cy + radius * start.sin(),
            };
            for i in 1..=steps {
                let a = start + sweep * (i as f32 / steps as f32);
                let next = D2D_POINT_2F {
                    x: cx + radius * a.cos(),
                    y: cy + radius * a.sin(),
                };
                ctx.DrawLine(prev, next, &brush, 2.2, None);
                prev = next;
            }
        }
    }
}

fn paint_compact_vertical(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    brands: &BrandIcons,
    cover: Option<&ID2D1Bitmap1>,
    body: RectF,
    palette: &Palette,
    state: &CompactRenderState,
    edge: Edge,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);
    let cx = body.x + body.w * 0.5;

    match state.mode {
        CompactViewMode::Clock => {
            let n = state.badges.len().min(6);
            let strip = if n > 0 {
                n as f32 * V_ICON + (n - 1) as f32 * V_ICON_GAP
            } else {
                0.0
            };
            let has_w = state.weather_temp.is_some();
            let block =
                18.0 + if n > 0 { 5.0 + strip } else { 0.0 } + if has_w { 19.0 } else { 0.0 };
            let y0 = body.y + (body.h - block) * 0.5;
            draw_clock(
                ctx,
                formats,
                &state.time_text,
                D2D_RECT_F {
                    left: body.x + 2.0,
                    top: y0,
                    right: body.x + body.w - 2.0,
                    bottom: y0 + 18.0,
                },
                text1,
                true,
            );
            let mut cur_y = y0 + 22.0;
            for kind in state.badges.iter().take(6) {
                paint_kind_icon(
                    ctx,
                    brands,
                    RectF {
                        x: cx - V_ICON * 0.5,
                        y: cur_y,
                        w: V_ICON,
                        h: V_ICON,
                    },
                    kind,
                    alpha,
                );
                cur_y += V_ICON + V_ICON_GAP;
            }
            if let Some(temp) = &state.weather_temp {
                let wy = if n > 0 { cur_y + 3.0 } else { y0 + 20.0 };
                draw_text(
                    ctx,
                    &formats.label_sm,
                    temp,
                    D2D_RECT_F {
                        left: body.x + 2.0,
                        top: wy,
                        right: body.x + body.w - 2.0,
                        bottom: wy + 15.0,
                    },
                    text2,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
        }
        CompactViewMode::Pet => {
            let scale = (body.w / 64.).min(0.9);
            let badge_h = if state.badges.is_empty() {
                0.0
            } else {
                let n = state.badges.len().min(6) as f32;
                n * V_ICON + (n - 1.0) * V_ICON_GAP + 14.0
            };
            let pet_bounds = if badge_h > 0.0 {
                RectF {
                    x: body.x,
                    y: body.y,
                    w: body.w,
                    h: (body.h - badge_h).max(0.0),
                }
            } else {
                body
            };
            let radius = if badge_h > 0.0 { 10.0 } else { 0.0 };
            paint_pet(
                ctx,
                formats,
                state.pet_center(body, edge),
                pet_bounds,
                radius,
                palette,
                state.pet,
                scale,
                alpha,
            );
            paint_v_badge_column(ctx, brands, body, &state.badges, alpha);
        }
        CompactViewMode::Monitor => {
            let m = &state.monitor;
            let down = if m.down_text.is_empty() { "↓0K" } else { m.down_text.as_str() };
            let up = if m.up_text.is_empty() { "↑0K" } else { m.up_text.as_str() };
            let cpu_s = format!("C{}%", m.cpu_pct);
            let ram_s = format!("R{}%", m.ram_pct);
            let lines = [
                (down, d2d_color(Rgba::rgb(0x30D158), alpha)),
                (up, d2d_color(Rgba::rgb(0x64D2FF), alpha)),
                (cpu_s.as_str(), text1),
                (ram_s.as_str(), text2),
            ];
            let mut y = body.y + 14.0;
            for (txt, col) in lines {
                draw_text(
                    ctx,
                    &formats.label_sm,
                    txt,
                    D2D_RECT_F {
                        left: body.x + 2.0,
                        top: y,
                        right: body.x + body.w - 2.0,
                        bottom: y + 18.0,
                    },
                    col,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
                y += 22.0;
            }
            paint_v_badge_column(ctx, brands, body, &state.badges, alpha);
        }
        CompactViewMode::Media => {
            let cover_rect = RectF {
                x: cx - 14.0,
                y: body.y + 10.0,
                w: 28.0,
                h: 28.0,
            };
            if let Some(bmp) = cover {
                draw_cover_rounded(ctx, bmp, cover_rect, 7.0, alpha);
            } else {
                let chip = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cover_rect.x,
                        top: cover_rect.y,
                        right: cover_rect.x + cover_rect.w,
                        bottom: cover_rect.y + cover_rect.h,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                };
                unsafe {
                    if let Ok(b) = ctx
                        .CreateSolidColorBrush(&d2d_color(palette.card, (1.4 * alpha).min(1.0)), None)
                    {
                        ctx.FillRoundedRectangle(&chip, &b);
                    }
                }
                draw_text(
                    ctx,
                    &formats.icon_sm,
                    &Glyphs::MUSIC.to_string(),
                    chip.rect,
                    text1,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
            formats.side_caption.paint(ctx, state, body, text1);
            if state.media_title.is_empty() && !state.media_playing {
                paint_v_badge_column(ctx, brands, body, &state.badges, alpha);
                return;
            }
            paint_equalizer(
                ctx,
                cx - 12.3,
                body.y + 84.0,
                &state.bars,
                bar_color(state, palette, alpha),
            );
            paint_play_control(ctx,formats,state,state.media_play_rect(body,Edge::Left),palette,alpha);
            paint_v_badge_column(ctx, brands, body, &state.badges, alpha);
        }
        CompactViewMode::Volume => {
            let icon = if state.muted || state.volume <= 0.001 {
                Glyphs::MUTE
            } else {
                Glyphs::VOLUME
            };
            draw_text(
                ctx,
                &formats.icon_sm,
                &icon.to_string(),
                D2D_RECT_F {
                    left: body.x,
                    top: body.y + 10.0,
                    right: body.x + body.w,
                    bottom: body.y + 30.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            let val = if state.muted {
                "静音".to_string()
            } else {
                format!("{}", (state.volume.clamp(0.0, 1.0) * 100.0).round() as u32)
            };
            draw_text(
                ctx,
                &formats.body_sub,
                &val,
                D2D_RECT_F {
                    left: body.x,
                    top: body.y + 30.0,
                    right: body.x + body.w,
                    bottom: body.y + 48.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            let track_h = (body.h - 84.0).max(20.0);
            let track = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - 2.5,
                    top: body.y + 52.0,
                    right: cx + 2.5,
                    bottom: body.y + 52.0 + track_h,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            };
            let fill_h = if state.muted {
                0.0
            } else {
                track_h * state.volume.clamp(0.0, 1.0)
            };
            unsafe {
                if let Some(tb) = crate::d2d::solid_brush(ctx, &d2d_color(palette.track, alpha)) {
                    ctx.FillRoundedRectangle(&track, &tb);
                }
                if fill_h > 1.0 {
                    let fill = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: track.rect.left,
                            top: track.rect.bottom - fill_h,
                            right: track.rect.right,
                            bottom: track.rect.bottom,
                        },
                        radiusX: 2.5,
                        radiusY: 2.5,
                    };
                    if let Some(fb) = crate::d2d::solid_brush(ctx, &d2d_color(palette.text, alpha))
                    {
                        ctx.FillRoundedRectangle(&fill, &fb);
                    }
                }
            }
            draw_text(
                ctx,
                &formats.label_sm,
                "音量",
                D2D_RECT_F {
                    left: body.x,
                    top: body.y + body.h - 20.0,
                    right: body.x + body.w,
                    bottom: body.y + body.h - 6.0,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
        CompactViewMode::Activity => {
            if let Some(act) = &state.activity {
                let acc = act.accent.unwrap_or(palette.on);
                draw_text(
                    ctx,
                    &formats.icon_md,
                    &act.glyph.to_string(),
                    D2D_RECT_F {
                        left: body.x,
                        top: body.y + 18.0,
                        right: body.x + body.w,
                        bottom: body.y + 42.0,
                    },
                    d2d_color(acc, alpha),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
                draw_text(
                    ctx,
                    &formats.label_sm,
                    &act.title,
                    D2D_RECT_F {
                        left: body.x + 4.0,
                        top: body.y + 46.0,
                        right: body.x + body.w - 4.0,
                        bottom: body.y + 68.0,
                    },
                    text1,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
                if !act.sub.is_empty() {
                    draw_text(
                        ctx,
                        &formats.label_sm,
                        &act.sub,
                        D2D_RECT_F {
                            left: body.x + 4.0,
                            top: body.y + 70.0,
                            right: body.x + body.w - 4.0,
                            bottom: body.y + 92.0,
                        },
                        text2,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    );
                }
            }
        }
    }
}

fn paint_v_badge_column(
    ctx: &ID2D1DeviceContext,
    brands: &BrandIcons,
    body: RectF,
    badges: &[String],
    alpha: f32,
) {
    if badges.is_empty() {
        return;
    }
    let n = badges.len().min(6);
    let strip = n as f32 * V_ICON + (n - 1) as f32 * V_ICON_GAP;
    let x = body.x + body.w * 0.5 - V_ICON * 0.5;
    let mut y = body.y + body.h - 6.0 - strip;
    for kind in badges.iter().take(6) {
        paint_kind_icon(
            ctx,
            brands,
            RectF {
                x,
                y,
                w: V_ICON,
                h: V_ICON,
            },
            kind,
            alpha,
        );
        y += V_ICON + V_ICON_GAP;
    }
}

fn paint_badges(
    ctx: &ID2D1DeviceContext,
    brands: &BrandIcons,
    rect: RectF,
    badges: &[String],
    alpha: f32,
) {
    if badges.is_empty() || rect.w < BADGE_ICON {
        return;
    }
    let n = badges.len().min(6);
    let total = n as f32 * BADGE_ICON + (n - 1) as f32 * IDLE_ICON_GAP;
    let mut x = rect.x + (rect.w - total) * 0.5;
    let y = rect.y + (rect.h - BADGE_ICON) * 0.5;
    for kind in badges.iter().take(6) {
        paint_kind_icon(
            ctx,
            brands,
            RectF {
                x,
                y,
                w: BADGE_ICON,
                h: BADGE_ICON,
            },
            kind,
            alpha,
        );
        x += BADGE_ICON + IDLE_ICON_GAP;
    }
}

fn paint_play_control(
    ctx:&ID2D1DeviceContext, formats:&TextFormats, state:&CompactRenderState,
    play:RectF,palette:&Palette,alpha:f32
){
    let rect=D2D_RECT_F{left:play.x,top:play.y,right:play.x+play.w,bottom:play.y+play.h};
    if state.can_play_pause && (state.play_hover || state.play_pressed){
        let bg=d2d_color(palette.text,if state.play_pressed {0.22*alpha}else{0.12*alpha});
        unsafe{
            if let Some(brush) = crate::d2d::solid_brush(ctx, &bg) {
                ctx.FillRoundedRectangle(&D2D1_ROUNDED_RECT{rect,radiusX:14.,radiusY:14.},&brush);
            }
        }
    }
    let glyph=if !state.can_play_pause {Glyphs::VOLUME}else if state.media_playing {Glyphs::PAUSE}else{Glyphs::PLAY};
    draw_text(ctx,&formats.media_control,&glyph.to_string(),rect,d2d_color(palette.text,alpha),DWRITE_TEXT_ALIGNMENT_CENTER);
}

fn marquee(elapsed: f32, full: f32) -> f32 {
    let phase = elapsed.rem_euclid(2. + (full + 40.) / 34.);
    (phase - 2.).max(0.) * 34.
}

#[cfg(test)]
mod music_tests {
    use super::*;
    #[test]
    fn long_line_waits_scrolls_and_resets() {
        assert_eq!(marquee(1.9, 300.), 0.);
        assert_eq!(marquee(3., 300.), 34.);
        assert_eq!(marquee(12., 300.), 0.);
        let mut state = CompactRenderState {
            mode: CompactViewMode::Media,
            media_playing: true,
            lyric_line: Some("text".into()),
            label_width: 244.,
            ..Default::default()
        };
        assert_eq!(state.size_hint().0, 380.);
        state.label_width = 800.;
        assert_eq!(state.size_hint().0, 440.);
    }
    #[test]
    fn bars_respond_to_output_and_settle_on_pause() {
        let mut state = CompactRenderState {
            media_playing: true,
            audio_peak: 0.8,
            ..Default::default()
        };
        for _ in 0..20 {
            state.advance_bars(0.016);
        }
        assert!(state.bars.iter().all(|h| *h > 0.6));
        assert_ne!(state.bars[0], state.bars[1]);
        state.media_playing = false;
        for _ in 0..30 {
            state.advance_bars(0.016);
        }
        assert!(state.bars.iter().all(|h| (*h - 0.18).abs() < 0.001));
    }
}

fn paint_media_label(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    state: &CompactRenderState,
    rect: D2D_RECT_F,
    color: D2D1_COLOR_F,
) {
    use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
    let width = rect.right - rect.left;
    if width <= 0. {
        return;
    }
    let elapsed = (state.anim_time_s - state.label_since).max(0.);
    let k = if state.quiet || state.previous_label.is_empty() {
        1.
    } else {
        1. - (1. - (elapsed / 0.32).min(1.)).powi(3)
    };
    let draw = |text: &str, x: f32, y: f32, w: f32, a: f32, center: bool| {
        draw_text(
            ctx,
            &formats.media_line,
            text,
            D2D_RECT_F {
                left: rect.left + x,
                right: rect.left + x + w,
                top: rect.top + y,
                bottom: rect.bottom + y,
            },
            D2D1_COLOR_F {
                a: color.a * a,
                ..color
            },
            if center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            },
        );
    };
    let center = state.lyric_line.is_some();
    unsafe {
        ctx.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
    }
    if k < 1. {
        draw(&state.previous_label, 0., -9. * k, width, 1. - k, center);
    }
    let y = 9. * (1. - k);
    let label = if state.media_label.is_empty() {
        state.lyric_line.as_deref().unwrap_or(&state.media_title)
    } else {
        &state.media_label
    };
    if state.label_width <= width || state.quiet {
        draw(label, 0., y, width, k, center);
    } else {
        let offset = marquee(elapsed, state.label_width);
        draw(label, -offset, y, state.label_width + 4., k, false);
        let next = state.label_width + 40. - offset;
        if next < width {
            draw(label, next, y, state.label_width + 4., k, false);
        }
    }
    unsafe {
        ctx.PopAxisAlignedClip();
    }
}

impl CompactRenderState {
    pub fn advance_bars(&mut self, dt: f32) {
        let level = if self.media_playing {
            (self.audio_peak * 1.6).clamp(0., 1.)
        } else {
            0.
        };
        let blend = 1. - (-26. * dt).exp();
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let i = i as f32;
            let pulse = (self.anim_time_s * (7.3 + i * 2.1) + i * 1.7).sin().powi(2);
            let target = 0.18 + level * (0.55 + 0.45 * pulse);
            *bar += (target - *bar) * blend;
        }
    }
}

fn bar_color(state: &CompactRenderState, palette: &Palette, alpha: f32) -> D2D1_COLOR_F {
    let mut c = d2d_color(palette.text, alpha * 0.88);
    if let Some(accent) = state.accent {
        let tint = d2d_color(accent, 1.);
        let weight = if palette.dark { 0.56 } else { 0.36 };
        c.r += (tint.r - c.r) * weight;
        c.g += (tint.g - c.g) * weight;
        c.b += (tint.b - c.b) * weight;
    }
    c
}

fn paint_equalizer(
    ctx: &ID2D1DeviceContext,
    x: f32,
    cy: f32,
    bars: &[f32; 4],
    color: D2D1_COLOR_F,
) {
    unsafe {
        if let Some(brush) = crate::d2d::solid_brush(ctx, &color) {
            for (i, bar) in bars.iter().enumerate() {
                let h = 4. + 14. * bar;
                let bx = x + i as f32 * 7.;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bx,
                        top: cy - h * 0.5,
                        right: bx + 3.6,
                        bottom: cy + h * 0.5,
                    },
                    radiusX: 1.8,
                    radiusY: 1.8,
                };
                ctx.FillRoundedRectangle(&rr, &brush);
            }
        }
    }
}
