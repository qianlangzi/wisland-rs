use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1DeviceContext};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use wisland_core::shape::RectF;
use wisland_core::state::{NAV_H, PAD};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};

use super::{
    ExpandedHitZones, ExpandedRenderState, PageKey, contains, draw_text_aligned, fill_rounded,
};

/// Snapshot of an interrupted transition in body-local coordinates.
#[derive(Clone, Debug)]
pub struct NavOrigin {
    pub(super) pill: RectF,
    pub(super) tabs: Vec<(PageKey, RectF)>,
}

pub(crate) fn elastic_pill(mut r: RectF, velocity: f32) -> RectF {
    let speed = velocity.abs();
    if speed > 25.0 {
        let stretch = (speed * 0.012).min(12.0);
        let squash = (speed * 0.002).min(1.6);
        r.x -= stretch * if velocity > 0.0 { 0.75 } else { 0.25 };
        r.w += stretch;
        r.y += squash;
        r.h -= squash * 2.0;
    }
    r
}

fn lerp_rect(start: RectF, end: RectF, amount: f32) -> RectF {
    let t_pos = amount.clamp(-0.12, 1.12);
    let t_size = amount.clamp(-0.04, 1.06);
    RectF {
        x: start.x + (end.x - start.x) * t_pos,
        y: start.y + (end.y - start.y) * t_pos,
        w: (start.w + (end.w - start.w) * t_size).max(4.0),
        h: (start.h + (end.h - start.h) * t_size).max(4.0),
    }
}

fn tab_rects(body: RectF, tabs: &[PageKey], active: PageKey) -> Vec<(PageKey, RectF)> {
    let nav_y = body.y + PAD - 2.0;
    let nav_h = NAV_H;
    let right_reserved = if active == PageKey::Knowledge {
        70.0
    } else {
        36.0
    };
    let tab_h = nav_h - 4.0;
    let tab_y = nav_y + 2.0;
    let widths: Vec<f32> = tabs
        .iter()
        .map(|&k| {
            if k == active {
                34.0 + (k.label().chars().count() as f32) * 12.5 + 46.0
            } else {
                34.0
            }
        })
        .collect();
    let n = widths.len();
    let sum_w: f32 = widths.iter().sum();
    let content_width = body.w - PAD * 2.0;
    let (left, gap) = if n > 1 && tabs.first() == Some(&PageKey::Home) && content_width >= 480.0 {
        // Match the original nav row: the first icon is over the 200 px player card.
        let left = 100.0 - widths[0] / 2.0;
        let last =
            (content_width - 100.0 + widths[n - 1] / 2.0).min(content_width - right_reserved - 2.0);
        (left, ((last - left - sum_w) / (n as f32 - 1.0)).max(8.0))
    } else {
        let gap = if n > 1 {
            ((content_width - right_reserved - sum_w) / (n as f32 - 1.0)).clamp(4.0, 16.0)
        } else {
            0.0
        };
        let total_width = sum_w + gap * n.saturating_sub(1) as f32;
        let left = ((content_width - total_width) * 0.5)
            .min(content_width - right_reserved - total_width)
            .max(2.0);
        (left, gap)
    };
    let mut tx = body.x + PAD + left;
    let mut output = Vec::with_capacity(n);
    for (&key, &w) in tabs.iter().zip(&widths) {
        output.push((
            key,
            RectF {
                x: tx,
                y: tab_y,
                w,
                h: tab_h,
            },
        ));
        tx += w + gap;
    }

    output
}

pub(super) fn layout_nav(
    body: RectF,
    state: &ExpandedRenderState,
    active: PageKey,
    zones: &mut ExpandedHitZones,
) {
    zones.tabs = tab_rects(body, &state.visible_tabs, active);
    zones.nav_pill = zones
        .tabs
        .iter()
        .find(|(page, _)| *page == active)
        .map(|(_, rect)| *rect);
    if (state.nav_progress - 1.0).abs() > 0.001 {
        let normal;
        let (previous, start) = if let Some(snapshot) = &state.nav_origin
            && snapshot
                .tabs
                .iter()
                .map(|(k, _)| k)
                .eq(state.visible_tabs.iter())
        {
            (&snapshot.tabs, Some(snapshot.pill))
        } else {
            normal = tab_rects(
                RectF {
                    w: body.w,
                    ..Default::default()
                },
                &state.visible_tabs,
                state.nav_from,
            );
            let pill = normal
                .iter()
                .find(|(key, _)| *key == state.nav_from)
                .map(|(_, r)| *r);
            (&normal, pill)
        };
        let to_window = |r: RectF| RectF {
            x: body.x + r.x,
            y: body.y + r.y,
            ..r
        };
        if let Some(start) = start.map(to_window)
            && let Some(end) = zones.nav_pill
        {
            let mut pill = lerp_rect(start, end, state.nav_progress);
            if state.drag_tab.is_none() {
                pill = elastic_pill(pill, (end.x - start.x) * state.nav_velocity);
                // A long jump should not bounce into the settings or search buttons.
                pill.x = pill
                    .x
                    .clamp(start.x.min(end.x) - 7.0, start.x.max(end.x) + 7.0);
            }
            zones.nav_pill = Some(pill);
        }
        for ((_, current), (_, start)) in zones.tabs.iter_mut().zip(previous) {
            *current = lerp_rect(
                to_window(*start),
                *current,
                state.nav_progress.clamp(0.0, 1.0),
            );
        }
    }
}

pub(super) fn paint_nav_bar(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    zones: &ExpandedHitZones,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let pill_fg = d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha);

    let nav_pill = zones.nav_pill.map(|mut r| {
        if state.drag_tab == Some(state.active_tab) {
            r.x = state.drag_tab_x;
        }
        r
    });
    if let Some(r) = nav_pill {
        let rad = r.h * 0.5;
        fill_rounded(ctx, r, rad, d2d_color(palette.pill, alpha));
        // Subtle rim_top highlight stroke matching nav.py::_paint_pill (accent border while lifted)
        let rim_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: r.x + 0.5,
                top: r.y + 0.5,
                right: r.x + r.w - 0.5,
                bottom: r.y + r.h - 0.5,
            },
            radiusX: (rad - 0.5).max(1.0),
            radiusY: (rad - 0.5).max(1.0),
        };
        let lifted = state.drag_tab.is_some() && state.drag_tab_lift > 0.01;
        let rim_col = if lifted {
            d2d_color(palette.on, (150.0 / 255.0) * state.drag_tab_lift * alpha)
        } else {
            d2d_color(palette.rim1, 0.45 * alpha)
        };
        let rim_w = if lifted { 1.2 } else { 1.0 };
        unsafe {
            if let Ok(rb) = ctx.CreateSolidColorBrush(&rim_col, None) {
                ctx.DrawRoundedRectangle(&rim_rr, &rb, rim_w, None);
            }
        }
    }
    // 1. Top NavBar matching wisland/ui/nav.py
    for &(key, mut r) in &zones.tabs {
        if state.drag_tab == Some(key) {
            r.x = state.drag_tab_x;
        }
        let active = key == state.active_tab;
        let hovered = state.hover_tab == Some(key);
        let rad = r.h * 0.5;
        if active {
            draw_text_aligned(
                ctx,
                &formats.icon_md,
                &key.glyph().to_string(),
                RectF {
                    x: r.x,
                    y: r.y,
                    w: 34.0,
                    h: r.h,
                },
                pill_fg,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            draw_text_aligned(
                ctx,
                &formats.nav_bold,
                key.label(),
                RectF {
                    x: r.x + 30.0,
                    y: r.y,
                    w: (r.w - 34.0).max(1.0),
                    h: r.h,
                },
                pill_fg,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        } else {
            if hovered {
                fill_rounded(ctx, r, rad, d2d_color(palette.hover, 0.8 * alpha));
            }
            let icon_a = if hovered { 0.95 } else { 0.55 };
            draw_text_aligned(
                ctx,
                &formats.icon_md,
                &key.glyph().to_string(),
                RectF {
                    w: r.w.min(34.0),
                    ..r
                },
                d2d_color(palette.text, icon_a * alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }

        // Unread red badge dot on Messages tab matching nav.py:471-475
        if key == PageKey::Messages && state.msg_badge_count > 0 {
            let dot = D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: r.x + 17.0 + 7.0,
                    y: r.y + 8.0,
                },
                radiusX: 3.2,
                radiusY: 3.2,
            };
            unsafe {
                if let Ok(b) =
                    ctx.CreateSolidColorBrush(&d2d_color(Rgba::rgb(0xff453a), alpha), None)
                {
                    ctx.FillEllipse(&dot, &b);
                }
            }
        }
    }

    // Search button (left of Settings on Knowledge page) + Settings gear
    if let Some(sr) = zones.search_btn {
        let hovered = state.hover_pos.is_some_and(|p| contains(sr, p));
        let bg_a = if hovered {
            if state.pointer_down { 1.0 } else { 0.92 }
        } else {
            0.70
        };
        fill_rounded(
            ctx,
            sr,
            14.0,
            d2d_color(if hovered { palette.hover } else { palette.card }, bg_a * alpha),
        );
        draw_text_aligned(
            ctx,
            &formats.icon_sm,
            &Glyphs::SEARCH.to_string(),
            sr,
            if hovered {
                d2d_color(palette.text, alpha)
            } else {
                text2
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    if let Some(gr) = zones.settings_btn {
        let hovered = state.hover_pos.is_some_and(|p| contains(gr, p));
        if hovered {
            fill_rounded(
                ctx,
                gr,
                14.0,
                d2d_color(
                    palette.hover,
                    if state.pointer_down { 1.0 } else { 0.85 } * alpha,
                ),
            );
        }
        draw_text_aligned(
            ctx,
            &formats.icon_sm,
            &Glyphs::GEAR.to_string(),
            gr,
            if hovered {
                d2d_color(palette.text, alpha)
            } else {
                text2
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}
