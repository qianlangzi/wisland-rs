use wisland_core::shape::RectF;
use wisland_core::theme::{Glyphs, Palette, Rgba, kind_color};

use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_DEMI_BOLD,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteTextFormat,
};
use windows::core::{PCWSTR, w};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompactViewMode {
    #[default]
    Clock,
    Pet,
    Media,
    Activity,
    Volume,
}

#[derive(Clone, Debug, Default)]
pub struct ActivityBanner {
    pub glyph: char,
    pub title: String,
    pub sub: String,
    pub accent: Option<Rgba>,
}

#[derive(Clone, Debug)]
pub struct CompactRenderState {
    pub mode: CompactViewMode,
    pub time_text: String,
    pub weather_glyph: Option<char>,
    pub weather_temp: Option<String>,
    pub media_title: String,
    pub media_artist: String,
    pub media_playing: bool,
    pub lyric_line: Option<String>,
    pub audio_peak: f32,
    pub volume: f32,
    pub muted: bool,
    pub activity: Option<ActivityBanner>,
    pub badges: Vec<String>,
    pub anim_time_s: f32,
    pub pet_look: (f32, f32),
    pub pet_blink: f32,
    pub pet_surprise: f32,
}

impl Default for CompactRenderState {
    fn default() -> Self {
        Self {
            mode: CompactViewMode::Clock,
            time_text: "00:00".into(),
            weather_glyph: None,
            weather_temp: None,
            media_title: String::new(),
            media_artist: String::new(),
            media_playing: false,
            lyric_line: None,
            audio_peak: 0.0,
            volume: 0.5,
            muted: false,
            activity: None,
            badges: Vec::new(),
            anim_time_s: 0.0,
            pet_look: (0.0, 0.0),
            pet_blink: 0.0,
            pet_surprise: 0.0,
        }
    }
}

impl CompactRenderState {
    /// Returns the compact pill `(width, height)` matching `wisland/ui/compact.py`.
    pub fn size_hint(&self) -> (f32, f32) {
        let nb = self.badges.len() as f32;
        let badge_extra = if nb > 0.0 { nb * 18.0 + (nb - 1.0) * 5.0 + 12.0 } else { 0.0 };
        match self.mode {
            CompactViewMode::Volume => (260.0, 40.0),
            CompactViewMode::Activity => {
                let chars = self
                    .activity
                    .as_ref()
                    .map(|a| a.title.chars().count() + a.sub.chars().count())
                    .unwrap_or(8) as f32;
                ((120.0 + chars * 11.0).clamp(220.0, 440.0), 40.0)
            }
            CompactViewMode::Media => {
                if !self.media_playing && self.media_title.is_empty() {
                    (190.0, 36.0)
                } else if let Some(line) = &self.lyric_line {
                    let est = (146.0 + line.chars().count() as f32 * 13.0).clamp(300.0, 440.0);
                    (est + badge_extra, 36.0)
                } else {
                    (334.0 + badge_extra, 36.0)
                }
            }
            CompactViewMode::Pet => (150.0 + badge_extra, 34.0),
            CompactViewMode::Clock => {
                let base = if self.weather_temp.is_some() {
                    214.0
                } else {
                    156.0
                };
                (base + badge_extra, 34.0)
            }
        }
    }
}

pub struct TextFormats {
    pub time_bold: IDWriteTextFormat,
    pub body_medium: IDWriteTextFormat,
    pub body_sub: IDWriteTextFormat,
    pub icon_sm: IDWriteTextFormat,
    pub icon_md: IDWriteTextFormat,
}

impl TextFormats {
    pub fn new(dwrite: &IDWriteFactory, custom_family: &str) -> windows::core::Result<Self> {
        let ui_family = if !custom_family.trim().is_empty() {
            custom_family.trim()
        } else {
            "Microsoft YaHei UI"
        };
        let make = |family: &str, size: f32, weight| -> windows::core::Result<IDWriteTextFormat> {
            let fam_w: Vec<u16> = family.encode_utf16().chain(Some(0)).collect();
            let fmt = unsafe {
                dwrite.CreateTextFormat(
                    PCWSTR(fam_w.as_ptr()),
                    None,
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
        Ok(Self {
            time_bold: make(ui_family, 15.0, DWRITE_FONT_WEIGHT_DEMI_BOLD)?,
            body_medium: make(ui_family, 13.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
            body_sub: make(ui_family, 11.5, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_sm: make("Segoe Fluent Icons", 13.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_md: make("Segoe Fluent Icons", 15.0, DWRITE_FONT_WEIGHT_NORMAL)?,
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
        if let Ok(brush) = ctx.CreateSolidColorBrush(&color, None) {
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

/// Renders the Wisland compact pill content (Clock / Pet / Media / Volume / Activity)
/// directly onto the Direct2D GPU context with DirectWrite crisp typography.
pub fn paint_compact(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    body: RectF,
    palette: &Palette,
    state: &CompactRenderState,
    alpha: f32,
) {
    if alpha <= 0.01 || body.w < 40.0 || body.h < 22.0 {
        return;
    }
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);

    match state.mode {
        CompactViewMode::Clock => {
            // Left: bold HH:MM
            draw_text(
                ctx,
                &formats.time_bold,
                &state.time_text,
                D2D_RECT_F {
                    left: body.x + 16.0,
                    top: body.y,
                    right: body.x + 84.0,
                    bottom: body.y + body.h,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );

            // Center: unread notification source dots/chips
            paint_badges(ctx, body, &state.badges, alpha);

            // Right: weather glyph + temperature
            if let Some(temp) = &state.weather_temp {
                let g = state.weather_glyph.unwrap_or(Glyphs::CLOUD);
                let g_str = g.to_string();
                draw_text(
                    ctx,
                    &formats.icon_sm,
                    &g_str,
                    D2D_RECT_F {
                        left: body.x + body.w - 64.0,
                        top: body.y,
                        right: body.x + body.w - 44.0,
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
                        left: body.x + body.w - 44.0,
                        top: body.y,
                        right: body.x + body.w - 14.0,
                        bottom: body.y + body.h,
                    },
                    text1,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                );
            }
        }
        CompactViewMode::Pet => {
            paint_pet_face(ctx, body, palette, state, alpha);
            paint_badges(
                ctx,
                RectF {
                    x: body.x + body.w - 54.0,
                    y: body.y,
                    w: 44.0,
                    h: body.h,
                },
                &state.badges,
                alpha,
            );
        }
        CompactViewMode::Media => {
            // Left: rounded music accent chip
            let chip_r = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: body.x + 10.0,
                    top: body.y + (body.h - 22.0) * 0.5,
                    right: body.x + 32.0,
                    bottom: body.y + (body.h + 22.0) * 0.5,
                },
                radiusX: 6.0,
                radiusY: 6.0,
            };
            unsafe {
                if let Ok(b) = ctx.CreateSolidColorBrush(&d2d_color(palette.on, 0.85 * alpha), None)
                {
                    ctx.FillRoundedRectangle(&chip_r, &b);
                }
            }
            draw_text(
                ctx,
                &formats.icon_sm,
                &Glyphs::MUSIC.to_string(),
                chip_r.rect,
                d2d_color(palette.on_fg, alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );

            // Center: lyric line or title - artist
            let label = state
                .lyric_line
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if state.media_artist.is_empty() {
                        state.media_title.clone()
                    } else {
                        format!("{} · {}", state.media_title, state.media_artist)
                    }
                });
            draw_text(
                ctx,
                &formats.body_medium,
                &label,
                D2D_RECT_F {
                    left: body.x + 40.0,
                    top: body.y,
                    right: body.x + body.w - 58.0,
                    bottom: body.y + body.h,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );

            // Right: 4-bar live WASAPI equalizer
            paint_equalizer(
                ctx,
                body.x + body.w - 48.0,
                body.y + body.h * 0.5,
                state.audio_peak,
                state.media_playing,
                state.anim_time_s,
                d2d_color(palette.on, alpha),
            );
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
            let bar_y = body.y + (body.h - 6.0) * 0.5;
            let track = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bar_x,
                    top: bar_y,
                    right: bar_x + bar_w,
                    bottom: bar_y + 6.0,
                },
                radiusX: 3.0,
                radiusY: 3.0,
            };
            let fill_w = bar_w * if state.muted { 0.0 } else { state.volume.clamp(0.0, 1.0) };
            let fill = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bar_x,
                    top: bar_y,
                    right: bar_x + fill_w.max(0.0),
                    bottom: bar_y + 6.0,
                },
                radiusX: 3.0,
                radiusY: 3.0,
            };
            unsafe {
                if let Ok(tb) = ctx.CreateSolidColorBrush(&d2d_color(palette.track, alpha), None) {
                    ctx.FillRoundedRectangle(&track, &tb);
                }
                if fill_w > 1.0 {
                    if let Ok(fb) =
                        ctx.CreateSolidColorBrush(&d2d_color(palette.fill, alpha), None)
                    {
                        ctx.FillRoundedRectangle(&fill, &fb);
                    }
                }
            }
            let pct = format!("{}%", (state.volume.clamp(0.0, 1.0) * 100.0).round() as u32);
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

fn paint_badges(ctx: &ID2D1DeviceContext, rect: RectF, badges: &[String], alpha: f32) {
    if badges.is_empty() {
        return;
    }
    let r = 4.0_f32;
    let gap = 12.0_f32;
    let total = (badges.len() as f32 - 1.0) * gap;
    let mut cx = rect.x + rect.w * 0.5 - total * 0.5;
    let cy = rect.y + rect.h * 0.5;
    for kind in badges.iter().take(6) {
        let col = d2d_color(kind_color(kind), alpha);
        unsafe {
            if let Ok(b) = ctx.CreateSolidColorBrush(&col, None) {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: r,
                        radiusY: r,
                    },
                    &b,
                );
            }
        }
        cx += gap;
    }
}

fn paint_pet_face(
    ctx: &ID2D1DeviceContext,
    body: RectF,
    palette: &Palette,
    state: &CompactRenderState,
    alpha: f32,
) {
    let cx = body.x + body.w * 0.5 + state.pet_look.0 * 6.0;
    let cy = body.y + body.h * 0.5 + state.pet_look.1 * 2.5;
    let eye_gap = 12.0;
    let eye_w = 5.5 + state.pet_surprise * 1.5;
    let open = (1.0 - state.pet_blink.clamp(0.0, 0.92)).max(0.12);
    let eye_h = (11.0 + state.pet_surprise * 3.0) * open;

    let col = d2d_color(palette.text, 0.95 * alpha);
    unsafe {
        if let Ok(brush) = ctx.CreateSolidColorBrush(&col, None) {
            for sign in [-1.0_f32, 1.0_f32] {
                let ex = cx + sign * eye_gap;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ex - eye_w * 0.5,
                        top: cy - eye_h * 0.5,
                        right: ex + eye_w * 0.5,
                        bottom: cy + eye_h * 0.5,
                    },
                    radiusX: eye_w * 0.5,
                    radiusY: eye_w * 0.5,
                };
                ctx.FillRoundedRectangle(&rr, &brush);
            }
        }
    }
}

fn paint_equalizer(
    ctx: &ID2D1DeviceContext,
    x: f32,
    cy: f32,
    peak: f32,
    playing: bool,
    t: f32,
    color: D2D1_COLOR_F,
) {
    let amp = if playing {
        (0.25 + peak * 0.75).clamp(0.2, 1.0)
    } else {
        0.18
    };
    unsafe {
        if let Ok(brush) = ctx.CreateSolidColorBrush(&color, None) {
            for i in 0..4 {
                let phase = (t * 6.5 + i as f32 * 1.15).sin() * 0.5 + 0.5;
                let h = 4.0 + 12.0 * amp * (0.35 + 0.65 * phase);
                let bx = x + i as f32 * 6.0;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bx,
                        top: cy - h * 0.5,
                        right: bx + 3.0,
                        bottom: cy + h * 0.5,
                    },
                    radiusX: 1.5,
                    radiusY: 1.5,
                };
                ctx.FillRoundedRectangle(&rr, &brush);
            }
        }
    }
}
