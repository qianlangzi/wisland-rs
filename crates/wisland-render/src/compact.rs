use wisland_core::shape::{Edge, RectF};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1Bitmap1, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    IDWriteTextFormat,
};

use crate::brand::{BrandIcons, paint_kind_icon};
use crate::home_view::{PetFace, draw_cover_rounded, paint_pet};
use crate::paint::PaintContext;

mod horizontal;
mod media;
#[path = "side_caption.rs"]
mod side_caption;
mod timer;
mod typography;
mod vertical;
#[cfg(test)]
use media::marquee;
use media::{bar_color, paint_equalizer, paint_media_label, paint_play_control};
pub use typography::{SystemFonts, TextFormats};

const BADGE_LIMIT: usize = 6;

const BADGE_ICON: f32 = 18.0;
const IDLE_ICON_GAP: f32 = 5.0;
const V_ICON: f32 = 12.0;
const V_ICON_GAP: f32 = 2.0;

fn badge_extent(count: usize, icon: f32, gap: f32, padding: f32) -> f32 {
    let n = count.min(BADGE_LIMIT);
    if n == 0 {
        0.0
    } else {
        n as f32 * icon + (n - 1) as f32 * gap + padding
    }
}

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

impl CompactMonitorView {
    fn transfer_rates(&self) -> (&str, &str) {
        let down = if self.down_text.is_empty() {
            "↓0K"
        } else {
            &self.down_text
        };
        let up = if self.up_text.is_empty() {
            "↑0K"
        } else {
            &self.up_text
        };
        (down, up)
    }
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
        badge_extent(self.badges.len(), BADGE_ICON, IDLE_ICON_GAP, 14.0)
    }

    // Hit testing, the media label and the equalizer must agree on the space
    // to the right of the play control, including timer precedence.
    fn media_accessories(&self) -> (f32, f32) {
        let badges = badge_extent(self.badges.len(), BADGE_ICON, IDLE_ICON_GAP, 8.0);
        let side = if self.timer.is_some() {
            28.0
        } else if self.download.is_some() {
            66.0
        } else {
            0.0
        };
        (badges, side)
    }

    /// Interactive face zone inside the compact Pet capsule.
    /// Hovering or clicking the face interacts with the pet (gaze/mood/squish/tap),
    /// while the left/right (or top/bottom) margins remain available to expand the island.
    pub fn in_pet_zone(&self, body: RectF, edge: Edge, point: wisland_core::shape::PointF) -> bool {
        let depth = if edge.is_horizontal() { body.h } else { body.w };
        // Reserve the incoming face throughout the slide: the hover delay can
        // expire before the transition ends.
        if self.mode != CompactViewMode::Pet || depth <= 18.0 {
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
    pub fn in_play_zone(
        &self,
        body: RectF,
        edge: Edge,
        point: wisland_core::shape::PointF,
    ) -> bool {
        let depth = if edge.is_horizontal() { body.h } else { body.w };
        if self.mode != CompactViewMode::Media || self.media_title.is_empty() || depth <= 18.0 {
            return false;
        }
        let rect = self.media_play_rect(body, edge);
        let (left, right, top, bottom) = if edge.is_horizontal() {
            let right = if self.badges.is_empty() && self.timer.is_none() && self.download.is_none()
            {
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
        match self.mode {
            CompactViewMode::Media => self.media_accessories().1,
            CompactViewMode::Clock | CompactViewMode::Pet
                if self.timer.is_some() || self.download.is_some() =>
            {
                66.0
            }
            CompactViewMode::Monitor if self.timer.is_some() => 66.0,
            _ => 0.0,
        }
    }

    pub fn media_play_rect(&self, body: RectF, edge: Edge) -> RectF {
        if edge.is_horizontal() {
            let (badges, side_w) = self.media_accessories();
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
        if matches!(edge, Edge::Left | Edge::Right) {
            let strip = badge_extent(self.badges.len(), V_ICON, V_ICON_GAP, 0.0);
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

        let badge_extra = badge_extent(self.badges.len(), BADGE_ICON, IDLE_ICON_GAP, 12.0);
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
            draw_text(
                ctx,
                font,
                time,
                layer,
                d2d_color(shade, color.a * 0.65),
                align,
            );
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
    let paint = PaintContext {
        ctx,
        formats,
        palette,
        alpha,
    };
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
            paint.faded(1.0 - progress),
            brands,
            cover,
            shift(progress * distance),
            &previous,
            edge,
        );
        paint_compact_body(
            paint.faded(progress),
            brands,
            cover,
            shift(-(1.0 - progress) * distance),
            state,
            edge,
        );
        unsafe {
            ctx.PopAxisAlignedClip();
        }
    } else {
        paint_compact_body(paint, brands, cover, body, state, edge);
    }
}

fn paint_compact_body(
    paint: PaintContext<'_>,
    brands: &BrandIcons,
    cover: Option<&ID2D1Bitmap1>,
    body: RectF,
    state: &CompactRenderState,
    edge: Edge,
) {
    if paint.alpha <= 0.01 || body.w < 32.0 || body.h < 22.0 {
        return;
    }
    if edge.is_horizontal() {
        horizontal::paint(paint, brands, cover, body, state, edge);
    } else {
        vertical::paint(paint, brands, cover, body, state, edge);
    }
}

#[cfg(test)]
mod music_tests {
    use super::*;
    #[test]
    fn accessory_spacing_is_capped_and_timer_takes_priority() {
        let mut state = CompactRenderState {
            mode: CompactViewMode::Media,
            ..Default::default()
        };
        let body = RectF {
            x: 0.,
            y: 0.,
            w: 500.,
            h: 36.,
        };
        assert_eq!(state.media_play_rect(body, Edge::Top).x, 464.);
        assert_eq!(state.pet_badge_width(), 0.);
        state.badges = vec!["mail".to_owned(); 7];
        assert_eq!(state.pet_badge_width(), 147.);
        assert_eq!(state.media_play_rect(body, Edge::Bottom).x, 323.);
        state.download = Some(CompactDownloadView::default());
        assert_eq!(state.media_play_rect(body, Edge::Top).x, 257.);
        state.timer = Some(CompactTimerView {
            remaining_s: 59,
            running: true,
            is_break: false,
            progress: 0.,
        });
        assert_eq!(state.media_play_rect(body, Edge::Top).x, 295.);
        assert_eq!(state.media_play_rect(body, Edge::Left).x, 236.);
        assert_eq!(state.size_hint_for_edge(Edge::Right).1, 190.);
    }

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
