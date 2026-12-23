use std::mem::ManuallyDrop;

use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::core::Interface;
use wisland_core::shape::{PathCmd, PointF, RectF};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};
use crate::d2d::{build_d2d_path, make_radial_gradient};
use crate::home_images::HomeImages;
use crate::pages_m4::{draw_txt, fill_circle, fill_rr};
use crate::paint::PaintContext;

#[derive(Clone, Debug)]
pub struct LauncherTileView {
    pub index: usize,
    pub name: String,
    pub path: String,
    pub icon: String,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PetMood {
    #[default]
    Idle,
    Happy,
    Wink,
    Love,
    Star,
    Shy,
    Pout,
    Squint,
    Nom,
    Surprise,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PetFace {
    /// None uses the original animated vector expressions.
    pub pack_frame: Option<usize>,
    pub pack_generation: u64,
    pub fit: crate::pet_pack::PetFitMode,
    pub mood: PetMood,
    pub expression: f32,
    pub look: (f32, f32),
    pub blink: f32,
    pub tired: f32,
    pub bounce: f32,
    pub pulse: f32,
    pub press: f32,
}

impl PetFace {
    pub fn visibly_differs(self, previous: Self) -> bool {
        self.pack_frame != previous.pack_frame
            || self.pack_generation != previous.pack_generation
            || self.fit != previous.fit
            || self.mood != previous.mood
            || (self.expression - previous.expression).abs() >= 0.002
            || (self.look.0 - previous.look.0).abs() >= 0.005
            || (self.look.1 - previous.look.1).abs() >= 0.005
            || (self.blink - previous.blink).abs() >= 0.002
            || (self.tired - previous.tired).abs() >= 0.005
            || (self.bounce - previous.bounce).abs() >= 0.04
            || (self.press - previous.press).abs() >= 0.005
            || (self.mood == PetMood::Love && (self.pulse - previous.pulse).abs() >= 0.01)
    }
}

#[derive(Clone, Debug, Default)]
pub struct HomeView {
    pub media_title: String,
    pub media_artist: String,
    pub media_playing: bool,
    pub can_play_pause: bool,
    pub can_next: bool,
    pub can_prev: bool,
    pub position: Option<f64>,
    pub position_estimated: bool,
    pub duration: f64,
    pub can_seek: bool,
    /// Pointer preview is independent of background playback samples.
    pub seek_preview: Option<f64>,
    pub cover_hover: f32,
    pub pet: PetFace,
    pub pinned: bool,
    pub passthrough: bool,
    pub muted: bool,
    pub timer: Option<crate::compact::CompactTimerView>,
    pub launcher: Vec<LauncherTileView>,
    pub launcher_scroll: f32,
    pub hover: Option<HomeTarget>,
    pub pressed: Option<HomeTarget>,
}

impl HomeView {
    fn displayed_position(&self) -> Option<f64> {
        if self.can_seek
            && let Some(ratio) = self.seek_preview
        {
            return Some(ratio.clamp(0., 1.) * self.duration);
        }
        self.position
    }

    fn seek_highlight(&self) -> bool {
        self.can_seek && (self.hover == Some(HomeTarget::Seek) || self.seek_preview.is_some())
    }
}

#[test]
fn seek_visuals_preview_only_on_supported_players() {
    let mut view = HomeView {
        position: Some(10.),
        duration: 200.,
        hover: Some(HomeTarget::Seek),
        seek_preview: Some(0.75),
        ..Default::default()
    };
    assert_eq!(view.displayed_position(), Some(10.));
    assert!(!view.seek_highlight());
    view.can_seek = true;
    view.hover = None;
    assert!(view.seek_highlight());
    view.position = Some(11.);
    assert_eq!(view.displayed_position(), Some(150.));
    view.seek_preview = None;
    assert_eq!(view.displayed_position(), Some(11.));
    assert!(!view.seek_highlight());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeTarget {
    Previous,
    Play,
    Next,
    Seek,
    Pet,
    Pin,
    Passthrough,
    Mute,
    Settings,
    TimerPreset(u32),
    TimerToggle,
    TimerReset,
    AddLauncher,
    Launcher(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct HomeLayout {
    pub media: RectF,
    pub previous: RectF,
    pub play: RectF,
    pub next: RectF,
    pub seek: RectF,
    pub pet: RectF,
    pub timer_bar: RectF,
    pub launcher_strip: RectF,
    actions: [RectF; 4],
}

impl HomeLayout {
    pub fn new(content: RectF) -> Self {
        let cx = content.x + 100.0;
        let controls_y = content.y + 121.0;
        let actions = std::array::from_fn(|i| RectF {
            x: content.x + content.w - 145.0 + (i % 2) as f32 * 70.0,
            y: content.y + 24.0 + (i / 2) as f32 * 70.0,
            w: 70.0,
            h: 58.0,
        });
        let pet_w = (content.w - 374.0).max(0.0);
        Self {
            media: RectF {
                w: 200.0,
                h: 172.0,
                ..content
            },
            previous: RectF {
                x: cx - 62.0,
                y: controls_y + 3.0,
                w: 34.0,
                h: 34.0,
            },
            play: RectF {
                x: cx - 20.0,
                y: controls_y,
                w: 40.0,
                h: 40.0,
            },
            next: RectF {
                x: cx + 28.0,
                y: controls_y + 3.0,
                w: 34.0,
                h: 34.0,
            },
            seek: RectF {
                x: cx - 90.0,
                y: content.y + 96.0,
                w: 180.0,
                h: 24.0,
            },
            pet: RectF {
                x: content.x + 212.0,
                y: content.y + 8.0,
                w: pet_w,
                h: 130.0,
            },
            timer_bar: RectF {
                x: content.x + 206.0,
                y: content.y + 144.0,
                w: (content.w - 360.0).max(168.0),
                h: 30.0,
            },
            launcher_strip: RectF {
                y: content.y + 184.0,
                h: 46.0,
                ..content
            },
            actions,
        }
    }

    fn timer_preset_rects(&self) -> [(u32, RectF); 3] {
        let inset = 3.0;
        let gap = 2.0;
        let inner_w = (self.timer_bar.w - inset * 2.0 - gap * 2.0).max(60.0);
        let w = inner_w / 3.0;
        let presets = [25_u32, 5, 0];
        std::array::from_fn(|i| {
            (
                presets[i],
                RectF {
                    x: self.timer_bar.x + inset + i as f32 * (w + gap),
                    y: self.timer_bar.y + inset,
                    w,
                    h: self.timer_bar.h - inset * 2.0,
                },
            )
        })
    }

    fn timer_active_rects(&self) -> (RectF, RectF) {
        let reset = RectF {
            x: self.timer_bar.x + self.timer_bar.w - 27.0,
            y: self.timer_bar.y + 3.0,
            w: 24.0,
            h: self.timer_bar.h - 6.0,
        };
        let toggle = RectF {
            x: self.timer_bar.x,
            y: self.timer_bar.y,
            w: (self.timer_bar.w - 30.0).max(20.0),
            h: self.timer_bar.h,
        };
        (toggle, reset)
    }

    pub fn max_scroll(&self, count: usize) -> f32 {
        ((count + 1) as f32 * 46.0 - 2.0 - self.launcher_strip.w).max(0.0)
    }

    pub fn contains(rect: RectF, ptr: PointF) -> bool {
        ptr.x >= rect.x && ptr.x < rect.x + rect.w && ptr.y >= rect.y && ptr.y < rect.y + rect.h
    }

    fn launcher_slot(&self, slot: usize, view: &HomeView) -> RectF {
        RectF {
            x: self.launcher_strip.x + slot as f32 * 46.0 - view.launcher_scroll,
            y: self.launcher_strip.y + 1.0,
            w: 44.0,
            h: 44.0,
        }
    }

    pub fn hit(&self, ptr: PointF, view: &HomeView) -> Option<HomeTarget> {
        use HomeTarget::*;
        let controls = [
            (Previous, self.previous),
            (Play, self.play),
            (Next, self.next),
            (Pin, self.actions[0]),
            (Passthrough, self.actions[1]),
            (Mute, self.actions[2]),
            (Settings, self.actions[3]),
            (Pet, self.pet),
        ];
        if let Some((target, _)) = controls
            .into_iter()
            .find(|(_, rect)| Self::contains(*rect, ptr))
        {
            return Some(target);
        }
        if Self::contains(self.timer_bar, ptr) {
            if view.timer.is_some() {
                let (toggle, reset) = self.timer_active_rects();
                if Self::contains(reset, ptr) {
                    return Some(TimerReset);
                }
                if Self::contains(toggle, ptr) {
                    return Some(TimerToggle);
                }
            } else {
                for (mins, rect) in self.timer_preset_rects() {
                    if Self::contains(rect, ptr) {
                        return Some(TimerPreset(mins));
                    }
                }
            }
        }
        if view.can_seek && Self::contains(self.seek, ptr) {
            return Some(Seek);
        }
        if !Self::contains(self.launcher_strip, ptr) {
            return None;
        }
        if Self::contains(self.launcher_slot(0, view), ptr) {
            return Some(AddLauncher);
        }
        view.launcher.iter().enumerate().find_map(|(slot, tile)| {
            Self::contains(self.launcher_slot(slot + 1, view), ptr).then_some(Launcher(tile.index))
        })
    }
}

pub(crate) fn paint_home_page(
    paint: PaintContext<'_>,
    images: &HomeImages,
    layout: HomeLayout,
    view: &HomeView,
) {
    let PaintContext {
        ctx,
        formats,
        palette,
        alpha,
    } = paint;
    paint_player(ctx, formats, images, layout, palette, view, alpha);
    let mut center = layout.pet.center();
    center.y -= 4.;
    let pet_bounds = RectF {
        x: layout.pet.x + 6.0,
        y: layout.pet.y + 4.0,
        w: (layout.pet.w - 12.0).max(0.0),
        h: (layout.pet.h - 8.0).max(0.0),
    };
    paint_pet(paint, center, pet_bounds, 16.0, view.pet, 2.3);
    paint_timer_bar(paint, layout, view);
    let actions = [
        (
            HomeTarget::Pin,
            if view.pinned {
                Glyphs::PIN
            } else {
                Glyphs::EYE
            },
            if view.pinned {
                "常驻展开"
            } else {
                "悬停展开"
            },
            view.pinned,
        ),
        (
            HomeTarget::Passthrough,
            Glyphs::POINTER,
            "可穿透",
            view.passthrough,
        ),
        (
            HomeTarget::Mute,
            if view.muted {
                Glyphs::MUTE
            } else {
                Glyphs::VOLUME
            },
            if view.muted { "已静音" } else { "静音" },
            view.muted,
        ),
        (HomeTarget::Settings, Glyphs::GEAR, "设置", false),
    ];
    for ((target, glyph, label, active), rect) in actions.into_iter().zip(layout.actions) {
        let rect = paint_hover(ctx, view, target, rect, palette, alpha);
        let icon = if active { palette.on } else { palette.text };
        draw_txt(
            ctx,
            &formats.icon_lg,
            &glyph.to_string(),
            RectF {
                y: rect.y + 6.0,
                h: 26.0,
                ..rect
            },
            d2d_color(icon, 0.9 * alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            label,
            RectF {
                y: rect.y + 32.0,
                h: 18.0,
                ..rect
            },
            d2d_color(icon, if active { alpha } else { palette.t2 * alpha }),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    paint_launchers(ctx, formats, images, layout, palette, view, alpha);
}

fn paint_timer_bar(paint: PaintContext<'_>, layout: HomeLayout, view: &HomeView) {
    let PaintContext {
        ctx,
        formats,
        palette,
        alpha,
    } = paint;
    if layout.timer_bar.w < 80.0 {
        return;
    }
    let bar = layout.timer_bar;
    fill_rr(ctx, bar, 15.0, d2d_color(palette.card, 0.9 * alpha));

    if let Some(timer) = &view.timer {
        let (toggle_r, reset_r) = layout.timer_active_rects();
        let accent = timer.accent();
        if view.hover == Some(HomeTarget::TimerToggle) {
            fill_rr(
                ctx,
                RectF {
                    x: toggle_r.x + 2.0,
                    y: toggle_r.y + 2.0,
                    w: (toggle_r.w - 2.0).max(16.0),
                    h: toggle_r.h - 4.0,
                },
                13.0,
                d2d_color(palette.hover, 0.85 * alpha),
            );
        }
        timer.paint_ring(paint, bar.x + 16.0, bar.center().y, 7.5);
        let state_lbl = if !timer.running {
            "暂停"
        } else if timer.is_break {
            "休息"
        } else {
            "专注"
        };
        let clock_txt = timer.clock_text();
        draw_txt(
            ctx,
            &formats.label_sm,
            state_lbl,
            RectF {
                x: bar.x + 29.0,
                y: bar.y,
                w: 32.0,
                h: bar.h,
            },
            d2d_color(accent, alpha),
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.nav_bold,
            &clock_txt,
            RectF {
                x: bar.x + 60.0,
                y: bar.y,
                w: (bar.w - 92.0).max(36.0),
                h: bar.h,
            },
            d2d_color(palette.text, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        if view.hover == Some(HomeTarget::TimerReset) {
            fill_circle(
                ctx,
                reset_r.center().x,
                reset_r.center().y,
                11.0,
                d2d_color(palette.hover, alpha),
            );
        }
        draw_txt(
            ctx,
            &formats.icon_sm,
            &Glyphs::CLOSE.to_string(),
            reset_r,
            d2d_color(palette.text, palette.t2 * alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    } else {
        for (mins, rect) in layout.timer_preset_rects() {
            let hovered = view.hover == Some(HomeTarget::TimerPreset(mins));
            if hovered {
                fill_rr(ctx, rect, 12.0, d2d_color(palette.hover, 0.9 * alpha));
            }
            let (dot_col, label) = match mins {
                25 => (Some(Rgba::rgb(0xff9f0a)), "25m"),
                5 => (Some(Rgba::rgb(0x30d158)), "5m"),
                _ => (None, "自定义"),
            };
            if let Some(col) = dot_col {
                fill_circle(
                    ctx,
                    rect.x + 12.0,
                    rect.center().y,
                    3.2,
                    d2d_color(col, if hovered { alpha } else { 0.85 * alpha }),
                );
                draw_txt(
                    ctx,
                    &formats.label_sm,
                    label,
                    RectF {
                        x: rect.x + 17.0,
                        y: rect.y,
                        w: (rect.w - 20.0).max(16.0),
                        h: rect.h,
                    },
                    d2d_color(
                        palette.text,
                        if hovered { alpha } else { palette.t2 * alpha },
                    ),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            } else {
                draw_txt(
                    ctx,
                    &formats.label_sm,
                    label,
                    rect,
                    d2d_color(
                        palette.text,
                        if hovered { alpha } else { palette.t2 * alpha },
                    ),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
        }
    }
}

fn paint_player(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    images: &HomeImages,
    layout: HomeLayout,
    palette: &Palette,
    view: &HomeView,
    alpha: f32,
) {
    let center = layout.play.center().x;
    let h = view.cover_hover.clamp(0.0, 1.0);
    let size = 58.0 * (1.0 + 0.07 * h);
    let cover = RectF {
        x: center - size * 0.5,
        y: layout.media.y + 20.0 - (size - 58.0) * 0.5 - 2.5 * h,
        w: size,
        h: size,
    };
    if let Some((bitmap, tint)) = &images.cover {
        if h > 0.01 {
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: d2d_color(*tint, 0.59 * h * alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: d2d_color(*tint, 0.0),
                },
            ];
            let c = cover.center();
            unsafe {
                if let Some(brush) =
                    make_radial_gradient(formats, ctx, &stops, point(c.x, c.y + 6.0), size * 0.8)
                {
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: point(c.x, c.y + 5.0),
                            radiusX: size * 0.8,
                            radiusY: size * 0.8,
                        },
                        &brush,
                    );
                }
            }
        }
        draw_cover(ctx, bitmap, cover, alpha);
    } else {
        fill_rr(
            ctx,
            cover,
            13.0,
            d2d_color(palette.card, (1.6 * alpha).min(1.0)),
        );
        draw_txt(
            ctx,
            &formats.icon_lg,
            &Glyphs::MUSIC.to_string(),
            cover,
            d2d_color(palette.text, 0.6 * alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let label = if view.media_title.is_empty() {
        "未在播放".into()
    } else if view.media_artist.is_empty() {
        view.media_title.clone()
    } else {
        format!("{} · {}", view.media_title, view.media_artist)
    };
    let title = RectF {
        x: center - 92.0,
        y: cover.y + size,
        w: 184.0,
        h: 20.0,
    };
    let shadow = if palette.dark {
        Rgba::new(0, 0, 0, 120)
    } else {
        Rgba::new(255, 255, 255, 170)
    };
    for (dx, dy) in [(0.0, 0.7), (0.7, 0.0), (-0.7, 0.0), (0.0, -0.7)] {
        draw_txt(
            ctx,
            &formats.home_track,
            &label,
            RectF {
                x: title.x + dx,
                y: title.y + dy,
                ..title
            },
            d2d_color(shadow, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    let fg = d2d_color(palette.text, alpha);
    draw_txt(
        ctx,
        &formats.home_track,
        &label,
        title,
        fg,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    let highlight = view.seek_highlight();
    let position = view.displayed_position();
    let h = if highlight {
        6.0
    } else if view.can_seek {
        4.0
    } else {
        3.0
    };
    let bar = RectF {
        y: layout.seek.y + 8.0 - h / 2.0,
        h,
        ..layout.seek
    };
    fill_rr(ctx, bar, h / 2.0, d2d_color(palette.track, alpha));
    if let Some(pos) = position
        && view.duration > 0.0
    {
        let width = bar.w * (pos / view.duration).clamp(0.0, 1.0) as f32;
        let opacity = if view.can_seek { 0.85 } else { 0.48 };
        if width > 0. {
            fill_rr(
                ctx,
                RectF {
                    w: width.max(h),
                    ..bar
                },
                h / 2.0,
                d2d_color(palette.text, opacity * alpha),
            );
        }
        if highlight {
            fill_circle(ctx, bar.x + width, bar.center().y, 5., fg);
        }
    }
    let time_fg = d2d_color(palette.text, palette.t3 * alpha);
    let times = RectF {
        y: layout.seek.y + 13.0,
        h: 14.0,
        ..layout.seek
    };
    let position = position
        .map(|pos| {
            if view.position_estimated {
                format!("≈{}", format_time(pos))
            } else {
                format_time(pos)
            }
        })
        .unwrap_or_else(|| "--:--".into());
    draw_txt(
        ctx,
        &formats.home_number,
        &position,
        times,
        time_fg,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    if view.duration > 0.0 {
        draw_txt(
            ctx,
            &formats.home_number,
            &format_time(view.duration),
            times,
            time_fg,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
    }

    let glyph = if view.media_playing {
        Glyphs::PAUSE
    } else {
        Glyphs::PLAY
    };
    for (target, glyph, rect, primary) in [
        (HomeTarget::Previous, Glyphs::PREV, layout.previous, false),
        (HomeTarget::Play, glyph, layout.play, true),
        (HomeTarget::Next, Glyphs::NEXT, layout.next, false),
    ] {
        let available = match target {
            HomeTarget::Play => view.can_play_pause,
            HomeTarget::Next => view.can_next,
            HomeTarget::Previous => view.can_prev,
            _ => true,
        };
        if !available {
            draw_txt(
                ctx,
                if primary {
                    &formats.icon_lg
                } else {
                    &formats.icon_md
                },
                &glyph.to_string(),
                rect,
                d2d_color(palette.text, 0.26 * alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            continue;
        }
        let rect = if primary {
            let scale = if view.pressed == Some(target) {
                0.94
            } else {
                1.0
            };
            let r = RectF {
                x: rect.center().x - rect.w * scale / 2.0,
                y: rect.center().y - rect.h * scale / 2.0,
                w: rect.w * scale,
                h: rect.h * scale,
            };
            let bg = if view.hover == Some(target) || view.pressed == Some(target) {
                palette.hover
            } else {
                palette.card
            };
            fill_circle(
                ctx,
                r.center().x,
                r.center().y,
                r.w * 0.5,
                d2d_color(bg, alpha),
            );
            r
        } else {
            paint_hover(ctx, view, target, rect, palette, alpha)
        };
        let font = if primary {
            &formats.icon_lg
        } else {
            &formats.icon_md
        };
        draw_txt(
            ctx,
            font,
            &glyph.to_string(),
            rect,
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}

fn format_time(seconds: f64) -> String {
    let elapsed = seconds.max(0.0) as u64;
    format!("{}:{:02}", elapsed / 60, elapsed % 60)
}

fn d2rect(rect: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    }
}

fn rounded(rect: RectF, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: d2rect(rect),
        radiusX: radius,
        radiusY: radius,
    }
}

fn point(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

fn draw_cover(ctx: &ID2D1DeviceContext, bitmap: &ID2D1Bitmap1, cover: RectF, alpha: f32) {
    draw_cover_rounded(ctx, bitmap, cover, 13.0, alpha);
}

pub(crate) fn draw_cover_rounded(
    ctx: &ID2D1DeviceContext,
    bitmap: &ID2D1Bitmap1,
    cover: RectF,
    radius: f32,
    alpha: f32,
) {
    unsafe {
        let Ok(mask) = ctx
            .GetFactory()
            .and_then(|f| f.CreateRoundedRectangleGeometry(&rounded(cover, radius)))
        else {
            return;
        };
        let Ok(mask) = mask.cast() else { return };
        let mut params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: d2rect(cover),
            geometricMask: ManuallyDrop::new(Some(mask)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2 {
                M11: 1.0,
                M22: 1.0,
                ..Default::default()
            },
            opacity: 1.0,
            ..Default::default()
        };
        let size = bitmap.GetSize();
        let square = size.width.min(size.height);
        let source = RectF {
            x: (size.width - square) / 2.0,
            y: (size.height - square) / 2.0,
            w: square,
            h: square,
        };
        ctx.PushLayer(&params, None);
        ctx.DrawBitmap(
            bitmap,
            Some(&d2rect(cover)),
            alpha,
            D2D1_INTERPOLATION_MODE_LINEAR,
            Some(&d2rect(source)),
            None,
        );
        ctx.PopLayer();
        ManuallyDrop::drop(&mut params.geometricMask);
    }
}

fn paint_hover(
    ctx: &ID2D1DeviceContext,
    view: &HomeView,
    target: HomeTarget,
    rect: RectF,
    palette: &Palette,
    alpha: f32,
) -> RectF {
    let scale = if view.pressed == Some(target) {
        0.94
    } else {
        1.0
    };
    let r = RectF {
        x: rect.center().x - rect.w * scale / 2.0,
        y: rect.center().y - rect.h * scale / 2.0,
        w: rect.w * scale,
        h: rect.h * scale,
    };
    if view.hover == Some(target) || view.pressed == Some(target) {
        fill_rr(ctx, r, 13.0, d2d_color(palette.hover, alpha));
    }
    r
}

fn paint_launchers(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    images: &HomeImages,
    layout: HomeLayout,
    palette: &Palette,
    view: &HomeView,
    alpha: f32,
) {
    let clip = layout.launcher_strip;
    unsafe { ctx.PushAxisAlignedClip(&d2rect(clip), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
    let add = layout.launcher_slot(0, view);
    if add.x + add.w > clip.x {
        let r = paint_hover(ctx, view, HomeTarget::AddLauncher, add, palette, alpha);
        let outline = RectF {
            x: r.x + 2.0,
            y: r.y + 2.0,
            w: r.w - 4.0,
            h: r.h - 4.0,
        };
        unsafe {
            let dash = ctx
                .GetFactory()
                .and_then(|factory| {
                    factory.CreateStrokeStyle(
                        &D2D1_STROKE_STYLE_PROPERTIES {
                            dashStyle: D2D1_DASH_STYLE_DASH,
                            ..Default::default()
                        },
                        None,
                    )
                })
                .ok();
            if let Ok(brush) =
                ctx.CreateSolidColorBrush(&d2d_color(palette.text, palette.t3 * alpha), None)
            {
                ctx.DrawRoundedRectangle(&rounded(outline, 11.0), &brush, 1.0, dash.as_ref());
            }
        }
        draw_txt(
            ctx,
            &formats.icon_md,
            &Glyphs::ADD.to_string(),
            r,
            d2d_color(palette.text, palette.t2 * alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    for (slot, tile) in view.launcher.iter().enumerate() {
        let rect = layout.launcher_slot(slot + 1, view);
        if rect.x + rect.w <= clip.x {
            continue;
        }
        if rect.x >= clip.x + clip.w {
            break;
        }
        let target = HomeTarget::Launcher(tile.index);
        let r = paint_hover(ctx, view, target, rect, palette, alpha);
        let icon = images.launchers.iter().find_map(|((path, icon), bitmap)| {
            (path == &tile.path && icon == &tile.icon)
                .then_some(bitmap.as_ref())
                .flatten()
        });
        if let Some(bitmap) = icon {
            let size = unsafe { bitmap.GetSize() };
            let scale = if view.hover == Some(target) {
                1.06
            } else {
                1.0
            };
            let scale = 28.0 * (r.w / rect.w) * scale / size.width.max(size.height);
            let (w, h) = (size.width * scale, size.height * scale);
            let dst = d2rect(RectF {
                x: r.center().x - w / 2.0,
                y: r.center().y - h / 2.0,
                w,
                h,
            });
            unsafe {
                ctx.DrawBitmap(
                    bitmap,
                    Some(&dst),
                    alpha,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                )
            };
        } else {
            let initial = tile.name.chars().next().unwrap_or('?');
            draw_txt(
                ctx,
                &formats.time_bold,
                &initial.to_string(),
                r,
                d2d_color(palette.text, 0.8 * alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }
    unsafe { ctx.PopAxisAlignedClip() };
}

pub(crate) fn paint_pet(
    paint: PaintContext<'_>,
    center: PointF,
    bounds: RectF,
    corner_radius: f32,
    face: PetFace,
    s: f32,
) {
    let PaintContext {
        ctx,
        formats,
        palette,
        alpha,
    } = paint;
    if crate::pet_pack::paint(ctx, formats, bounds, corner_radius, face, alpha) {
        return;
    }
    use PathCmd::*;
    use PetMood::*;
    let (look_x, look_y) = face.look;
    let x = center.x + look_x * 5.0 * s;
    let y = center.y + look_y * 3.0 * s + face.bounce;
    let mood = face.mood;
    let a = face.expression.clamp(0.0, 1.0);
    let press = face.press;
    let mut original = Matrix3x2::identity();
    if press > 0.001 {
        unsafe {
            ctx.GetTransform(&mut original);
            let squash = Matrix3x2 {
                M11: 1.0,
                M22: 1.0 - press * 0.28,
                M32: (y * 0.28 + 1.3 * s) * press,
                ..Default::default()
            };
            ctx.SetTransform(&(squash * original));
        }
    }
    let fg = d2d_color(palette.text, 0.95 * alpha);
    let pink = Rgba::new(255, 82, 133, 255);
    let factory = unsafe {
        ctx.GetFactory()
            .and_then(|f| f.cast::<ID2D1Factory1>())
            .ok()
    };
    let path = |cmds: &[PathCmd], ex, ey, color: D2D1_COLOR_F, stroke: f32| {
        if let Some(geometry) = factory
            .as_ref()
            .and_then(|f| build_d2d_path(f, cmds, (ex, ey)))
        {
            unsafe {
                if let Some(brush) = crate::d2d::solid_brush(ctx, &color) {
                    if stroke > 0.0 {
                        let style = factory.as_ref().and_then(|f| {
                            f.CreateStrokeStyle(
                                &D2D1_STROKE_STYLE_PROPERTIES1 {
                                    startCap: D2D1_CAP_STYLE_ROUND,
                                    endCap: D2D1_CAP_STYLE_ROUND,
                                    lineJoin: D2D1_LINE_JOIN_ROUND,
                                    ..Default::default()
                                },
                                None,
                            )
                            .ok()
                            .and_then(|s| s.cast::<ID2D1StrokeStyle>().ok())
                        });
                        ctx.DrawGeometry(&geometry, &brush, stroke, style.as_ref());
                    } else {
                        ctx.FillGeometry(&geometry, &brush, None);
                    }
                }
            }
        }
    };
    let p = PointF::new;
    for side in [-1.0f32, 1.0] {
        let ex = x + side * (13.0 + 3.0 * press) * s;
        let wide_mul = match mood {
            Star => 1.0 + 0.14 * a,
            Surprise => 1.0 + 0.24 * a,
            _ => 1.0,
        };
        let w = 11.0 * s * wide_mul * (1.0 + 0.25 * face.blink);
        let full_h = 15.0
            * s
            * (1.0 + 0.22 * (look_x * side).max(0.0))
            * (1.0 - 0.88 * face.blink)
            * wide_mul;
        let tired = 0.28 * face.tired;
        let eye_rect = RectF {
            x: ex - w / 2.0,
            y: y - full_h / 2.0 + full_h * tired,
            w,
            h: (full_h * (1.0 - tired)).max(1.6 * s),
        };
        if palette.dark && alpha > 0.05 {
            let glow = if mood == Love { pink } else { palette.on };
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: d2d_color(glow, 0.33 * alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: d2d_color(glow, 0.0),
                },
            ];
            unsafe {
                if let Some(brush) =
                    make_radial_gradient(formats, ctx, &stops, point(ex, y), w.max(full_h) * 0.85)
                {
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: point(ex, y),
                            radiusX: w * 0.95,
                            radiusY: full_h * 0.75 + 3.0 * s,
                        },
                        &brush,
                    );
                }
            }
        }
        let lid = match mood {
            Happy => a,
            Wink if side > 0.0 => a,
            Shy => a * 0.55,
            _ => 0.0,
        };
        if mood == Nom && a > 0.02 {
            let hw = 5.4 * s * a;
            path(
                &[
                    MoveTo(p(-hw, 1.8 * s)),
                    CubicTo(
                        p(-hw * 0.5, -5.2 * s * a),
                        p(hw * 0.5, -5.2 * s * a),
                        p(hw, 1.8 * s),
                    ),
                ],
                ex,
                y,
                fg,
                2.6 * s,
            );
        } else if mood == Love && a > 0.01 {
            let size = 15.0 * s * (0.6 + 0.4 * a) * (1.0 + 0.08 * face.pulse);
            path(
                &[
                    MoveTo(p(0.0, 0.42 * size)),
                    CubicTo(
                        p(-0.9 * size, -0.05 * size),
                        p(-0.45 * size, -0.75 * size),
                        p(0.0, -0.28 * size),
                    ),
                    CubicTo(
                        p(0.45 * size, -0.75 * size),
                        p(0.9 * size, -0.05 * size),
                        p(0.0, 0.42 * size),
                    ),
                    Close,
                ],
                ex,
                y,
                d2d_color(pink, a * alpha),
                0.0,
            );
        } else if mood == Squint && a > 0.02 {
            let k = 5.5 * s * a;
            path(
                &[
                    MoveTo(p(side * k, -k)),
                    LineTo(p(-side * k, 0.0)),
                    LineTo(p(side * k, k)),
                ],
                ex,
                y,
                fg,
                2.6 * s,
            );
        } else if mood == Pout && a > 0.02 {
            let hw = w * 0.5;
            let hh = eye_rect.h * 0.5;
            let dip = full_h * 0.36 * a;
            let (tl, tr) = if side < 0.0 {
                (-hh, -hh + dip)
            } else {
                (-hh + dip, -hh)
            };
            path(
                &[
                    MoveTo(p(-hw, tl)),
                    LineTo(p(hw, tr)),
                    LineTo(p(hw, hh - 3.0 * s)),
                    CubicTo(
                        p(hw, hh + 1.5 * s),
                        p(-hw, hh + 1.5 * s),
                        p(-hw, hh - 3.0 * s),
                    ),
                    Close,
                ],
                ex,
                eye_rect.center().y,
                fg,
                0.0,
            );
        } else if lid > 0.01 {
            let top = -full_h * (0.5 - tired);
            let bottom = full_h * (0.5 - 0.16 * lid);
            path(
                &[
                    MoveTo(p(-w * 0.5, bottom - w * 0.18)),
                    CubicTo(
                        p(-w * 0.55, top),
                        p(w * 0.55, top),
                        p(w * 0.5, bottom - w * 0.18),
                    ),
                    CubicTo(
                        p(w * 0.35, bottom - full_h * lid * 0.56),
                        p(-w * 0.35, bottom - full_h * lid * 0.56),
                        p(-w * 0.5, bottom - w * 0.18),
                    ),
                    Close,
                ],
                ex,
                y,
                fg,
                0.0,
            );
        } else {
            fill_rr(ctx, eye_rect, (w.min(eye_rect.h)) * 0.42, fg);
            if mood == Star && eye_rect.h > 6.0 * s {
                let star_color = if palette.dark {
                    Rgba::new(27, 28, 39, 255)
                } else {
                    Rgba::new(255, 255, 255, 255)
                };
                for (dx, dy, r) in [(1.4, -2.2, 3.4), (-2.2, 3.0, 1.6)] {
                    let r = r * s * a;
                    path(
                        &[
                            MoveTo(p(0.0, -r)),
                            LineTo(p(r * 0.27, -r * 0.27)),
                            LineTo(p(r, 0.0)),
                            LineTo(p(r * 0.27, r * 0.27)),
                            LineTo(p(0.0, r)),
                            LineTo(p(-r * 0.27, r * 0.27)),
                            LineTo(p(-r, 0.0)),
                            LineTo(p(-r * 0.27, -r * 0.27)),
                            Close,
                        ],
                        ex + dx * s,
                        y + dy * s,
                        d2d_color(star_color, alpha),
                        0.0,
                    );
                }
            }
        }
        let blush = match mood {
            Love => 0.8,
            Happy | Wink => 0.5,
            Shy => 1.0,
            Nom => 0.75,
            _ => 0.0,
        };
        if blush * a > 0.02 {
            unsafe {
                let color = d2d_color(Rgba::new(255, 124, 162, 150), alpha * blush * a);
                if let Some(brush) = crate::d2d::solid_brush(ctx, &color) {
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: point(ex + side * 7.5 * s, y + 8.25 * s),
                            radiusX: 4.4 * s,
                            radiusY: 2.4 * s,
                        },
                        &brush,
                    );
                }
            }
        }
    }
    let mouth_y = y + 9.9 * s;
    let ink = d2d_color(palette.text, 0.9 * a * alpha);
    match mood {
        Happy | Wink | Love | Shy | Nom => path(
            &[
                MoveTo(p(-3.5 * s, 0.0)),
                CubicTo(p(-s, 2.8 * s), p(s, 2.8 * s), p(3.5 * s, 0.0)),
            ],
            x,
            mouth_y,
            ink,
            1.8 * s,
        ),
        Pout => path(
            &[MoveTo(p(-3.0 * s, s)), LineTo(p(3.0 * s, s))],
            x,
            mouth_y,
            ink,
            1.8 * s,
        ),
        Squint => path(
            &[
                MoveTo(p(-3.0 * s, -s)),
                CubicTo(p(-s, 2.0 * s), p(s, 2.0 * s), p(3.0 * s, -s)),
            ],
            x,
            mouth_y,
            ink,
            1.8 * s,
        ),
        Star | Surprise => unsafe {
            if let Some(brush) = crate::d2d::solid_brush(ctx, &ink) {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: point(x, mouth_y + s),
                        radiusX: 2.4 * s,
                        radiusY: 2.8 * s,
                    },
                    &brush,
                    1.8 * s,
                    None,
                );
            }
        },
        Idle => {}
    }
    if press > 0.001 {
        unsafe { ctx.SetTransform(&original) };
    }
}
