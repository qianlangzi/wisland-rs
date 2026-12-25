use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Palette, Rgba};
use wisland_sdk::{PluginView, TextAlign, TextSize, UiNode, UiTone};

use crate::compact::{TextFormats, d2d_color};
use crate::pages::primitives::{fill_circle, fill_rr, stroke_rr};

use super::{ExpandedHitZones, ExpandedRenderState, contains, draw_text_aligned};

/// Intrinsic vertical height estimate (in logical pixels) for a `UiNode` inside a `Column`.
fn intrinsic_height(node: &UiNode) -> f32 {
    match node {
        UiNode::Column {
            gap,
            padding,
            children,
        } => {
            if children.is_empty() {
                padding * 2.0
            } else {
                let sum: f32 = children.iter().map(intrinsic_height).sum();
                padding * 2.0 + sum + gap * (children.len().saturating_sub(1) as f32)
            }
        }
        UiNode::Row {
            padding, children, ..
        } => {
            let max_h = children
                .iter()
                .map(intrinsic_height)
                .fold(0.0_f32, f32::max);
            padding * 2.0 + max_h
        }
        UiNode::Card {
            title,
            subtitle,
            padding,
            child,
            ..
        } => {
            let header = match (title.is_some(), subtitle.is_some()) {
                (true, true) => 40.0,
                (true, false) => 24.0,
                (false, true) => 20.0,
                (false, false) => 0.0,
            };
            padding * 2.0 + header + intrinsic_height(child)
        }
        UiNode::Text { size, .. } => match size {
            TextSize::Display => 46.0,
            TextSize::Title => 24.0,
            TextSize::Body => 20.0,
            TextSize::Caption => 17.0,
        },
        UiNode::Badge { .. } => 24.0,
        UiNode::Button { .. } => 34.0,
        UiNode::Toggle { description, .. } => {
            if description.is_some() {
                44.0
            } else {
                34.0
            }
        }
        UiNode::Progress { label, .. } => {
            if label.is_some() {
                30.0
            } else {
                12.0
            }
        }
        UiNode::Slider { .. } => 36.0,
        UiNode::Divider => 9.0,
        UiNode::Spacer { .. } => 0.0,
        UiNode::FixedSpace { size } => *size,
    }
}

fn is_flex(node: &UiNode) -> f32 {
    match node {
        UiNode::Spacer { flex } => (*flex).max(0.001),
        _ => 0.0,
    }
}

fn split_column(area: RectF, gap: f32, padding: f32, children: &[UiNode]) -> Vec<RectF> {
    let inner = inset(area, padding);
    if children.is_empty() {
        return Vec::new();
    }
    let total_gap = gap * (children.len().saturating_sub(1) as f32);
    let mut fixed_sum = 0.0;
    let mut flex_sum = 0.0;
    for child in children {
        let f = is_flex(child);
        if f > 0.0 {
            flex_sum += f;
        } else {
            fixed_sum += intrinsic_height(child);
        }
    }
    let remaining = (inner.h - total_gap - fixed_sum).max(0.0);
    let mut y = inner.y;
    let mut rects = Vec::with_capacity(children.len());
    for child in children {
        let f = is_flex(child);
        let h = if f > 0.0 && flex_sum > 0.0 {
            remaining * (f / flex_sum)
        } else {
            intrinsic_height(child)
        };
        rects.push(RectF {
            x: inner.x,
            y,
            w: inner.w,
            h: h.max(0.0),
        });
        y += h + gap;
    }
    rects
}

fn split_row(area: RectF, gap: f32, padding: f32, children: &[UiNode]) -> Vec<RectF> {
    let inner = inset(area, padding);
    if children.is_empty() {
        return Vec::new();
    }
    let total_gap = gap * (children.len().saturating_sub(1) as f32);
    let mut fixed_w = 0.0;
    let mut flex_total = 0.0;
    for child in children {
        match child {
            UiNode::FixedSpace { size } => fixed_w += *size,
            UiNode::Spacer { flex } => flex_total += (*flex).max(0.001),
            _ => flex_total += 1.0,
        }
    }
    let avail = (inner.w - total_gap - fixed_w).max(0.0);
    let mut x = inner.x;
    let mut rects = Vec::with_capacity(children.len());
    for child in children {
        let w = match child {
            UiNode::FixedSpace { size } => *size,
            UiNode::Spacer { flex } if flex_total > 0.0 => {
                avail * ((*flex).max(0.001) / flex_total)
            }
            _ if flex_total > 0.0 => avail * (1.0 / flex_total),
            _ => 0.0,
        };
        rects.push(RectF {
            x,
            y: inner.y,
            w: w.max(0.0),
            h: inner.h,
        });
        x += w + gap;
    }
    rects
}

fn inset(r: RectF, pad: f32) -> RectF {
    RectF {
        x: r.x + pad,
        y: r.y + pad,
        w: (r.w - pad * 2.0).max(0.0),
        h: (r.h - pad * 2.0).max(0.0),
    }
}

fn card_body_rect(
    area: RectF,
    title: &Option<String>,
    subtitle: &Option<String>,
    padding: f32,
) -> RectF {
    let inner = inset(area, padding);
    let header_h = match (title.is_some(), subtitle.is_some()) {
        (true, true) => 40.0,
        (true, false) => 24.0,
        (false, true) => 20.0,
        (false, false) => 0.0,
    };
    RectF {
        x: inner.x,
        y: inner.y + header_h,
        w: inner.w,
        h: (inner.h - header_h).max(0.0),
    }
}

fn slider_track_rect(area: RectF) -> RectF {
    RectF {
        x: area.x,
        y: area.y + (area.h - 14.0).max(18.0),
        w: area.w,
        h: 14.0,
    }
}

/// The whole track accepts clicks, but the knob center travels between inset ends.
struct SliderAxis {
    start: f32,
    travel: f32,
    radius: f32,
}

impl SliderAxis {
    fn new(track: RectF) -> Self {
        let width = track.w.max(0.0);
        // On narrow tracks reserve at least half the width for travel.
        let radius = (width * 0.25).min(6.0);
        Self {
            start: track.x + radius,
            travel: width - 2.0 * radius,
            radius,
        }
    }

    fn center(&self, value: f32) -> f32 {
        self.start + self.travel * value.clamp(0.0, 1.0)
    }
}

impl ExpandedHitZones {
    /// Also used while the mouse is captured and may be outside the track.
    pub fn plugin_slider_ratio(track: RectF, x: f32) -> f32 {
        let axis = SliderAxis::new(track);
        if axis.travel <= 0.0 {
            return 0.0;
        }
        // Preserve an exact maximum even when the layout has fractional coordinates.
        if x >= axis.center(1.0) {
            return 1.0;
        }
        ((x - axis.start) / axis.travel).clamp(0.0, 1.0)
    }
}

/// Computes interactive hit zones for a plugin's declarative [`PluginView`].
pub(super) fn layout_plugin_page(content: RectF, view: &PluginView, zones: &mut ExpandedHitZones) {
    layout_node(&view.root, content, zones);
}

fn layout_node(node: &UiNode, area: RectF, zones: &mut ExpandedHitZones) {
    match node {
        UiNode::Column {
            gap,
            padding,
            children,
        } => {
            for (child, rect) in children
                .iter()
                .zip(split_column(area, *gap, *padding, children))
            {
                layout_node(child, rect, zones);
            }
        }
        UiNode::Row {
            gap,
            padding,
            children,
        } => {
            for (child, rect) in children
                .iter()
                .zip(split_row(area, *gap, *padding, children))
            {
                layout_node(child, rect, zones);
            }
        }
        UiNode::Card {
            title,
            subtitle,
            padding,
            child,
            ..
        } => {
            let body = card_body_rect(area, title, subtitle, *padding);
            layout_node(child, body, zones);
        }
        UiNode::Button { id, disabled, .. } if !disabled => {
            zones.plugin_buttons.push((id.clone(), area));
        }
        UiNode::Toggle { id, .. } => {
            zones.plugin_buttons.push((id.clone(), area));
        }
        UiNode::Slider { id, .. } => {
            zones
                .plugin_sliders
                .push((id.clone(), slider_track_rect(area)));
        }
        _ => {}
    }
}

fn tone_rgba(palette: &Palette, tone: UiTone) -> Rgba {
    match tone {
        UiTone::Neutral => palette.text,
        UiTone::Accent => palette.on,
        UiTone::Success => Rgba::rgb(0x34c759),
        UiTone::Warning => Rgba::rgb(0xff9f0a),
        UiTone::Danger => Rgba::rgb(0xff453a),
        UiTone::Muted => palette.text,
    }
}

fn tone_text_color(palette: &Palette, tone: UiTone, alpha: f32) -> D2D1_COLOR_F {
    let base = tone_rgba(palette, tone);
    let mul = match tone {
        UiTone::Muted => palette.t2,
        _ => 1.0,
    };
    d2d_color(base, mul * alpha)
}

/// Paints a plugin's declarative [`PluginView`] natively with Direct2D and the active theme.
pub(super) fn paint_plugin_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    view: &PluginView,
    alpha: f32,
) {
    paint_node(ctx, formats, &view.root, content, palette, state, alpha);
}

fn paint_node(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    node: &UiNode,
    area: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    if area.w <= 1.0 || area.h <= 1.0 {
        return;
    }
    match node {
        UiNode::Column {
            gap,
            padding,
            children,
        } => {
            for (child, rect) in children
                .iter()
                .zip(split_column(area, *gap, *padding, children))
            {
                paint_node(ctx, formats, child, rect, palette, state, alpha);
            }
        }
        UiNode::Row {
            gap,
            padding,
            children,
        } => {
            for (child, rect) in children
                .iter()
                .zip(split_row(area, *gap, *padding, children))
            {
                paint_node(ctx, formats, child, rect, palette, state, alpha);
            }
        }
        UiNode::Card {
            title,
            subtitle,
            tone,
            padding,
            child,
        } => {
            let bg = match tone {
                UiTone::Neutral | UiTone::Muted => d2d_color(palette.card, alpha),
                _ => d2d_color(tone_rgba(palette, *tone), 0.14 * alpha),
            };
            fill_rr(ctx, area, 14.0, bg);
            let border = match tone {
                UiTone::Neutral | UiTone::Muted => d2d_color(palette.rim1, 0.35 * alpha),
                _ => d2d_color(tone_rgba(palette, *tone), 0.38 * alpha),
            };
            stroke_rr(ctx, area, 14.0, border, 1.0);

            let inner = inset(area, *padding);
            let mut y = inner.y;
            if let Some(t) = title {
                draw_text_aligned(
                    ctx,
                    &formats.title_sm,
                    t,
                    RectF {
                        x: inner.x,
                        y,
                        w: inner.w,
                        h: 20.0,
                    },
                    d2d_color(palette.text, alpha),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                y += 20.0;
            }
            if let Some(sub) = subtitle {
                draw_text_aligned(
                    ctx,
                    &formats.body_sub,
                    sub,
                    RectF {
                        x: inner.x,
                        y,
                        w: inner.w,
                        h: 16.0,
                    },
                    d2d_color(palette.text, palette.t2 * alpha),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
            }
            let body = card_body_rect(area, title, subtitle, *padding);
            paint_node(ctx, formats, child, body, palette, state, alpha);
        }
        UiNode::Text {
            text,
            size,
            tone,
            align,
        } => {
            let fmt = match size {
                TextSize::Display => &formats.temp_hero,
                TextSize::Title => &formats.title_sm,
                TextSize::Body => &formats.body_medium,
                TextSize::Caption => &formats.body_sub,
            };
            let dwrite_align = match align {
                TextAlign::Start => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::End => DWRITE_TEXT_ALIGNMENT_TRAILING,
            };
            draw_text_aligned(
                ctx,
                fmt,
                text,
                area,
                tone_text_color(palette, *tone, alpha),
                dwrite_align,
            );
        }
        UiNode::Badge { text, tone } => {
            let accent = tone_rgba(palette, *tone);
            let badge_h = area.h.min(24.0);
            let badge_r = RectF {
                x: area.x,
                y: area.y + (area.h - badge_h) * 0.5,
                w: area.w,
                h: badge_h,
            };
            fill_rr(ctx, badge_r, badge_h * 0.5, d2d_color(accent, 0.22 * alpha));
            draw_text_aligned(
                ctx,
                &formats.label_sm,
                text,
                badge_r,
                d2d_color(accent, alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
        UiNode::Button {
            label,
            glyph,
            tone,
            active,
            disabled,
            ..
        } => {
            let hovered = !disabled && state.hover_pos.is_some_and(|p| contains(area, p));
            let pressed = hovered && state.pointer_down;
            let rad = (area.h * 0.5).min(12.0);
            let fill = if *disabled {
                d2d_color(palette.card, 0.45 * alpha)
            } else if *active {
                let c = if matches!(tone, UiTone::Neutral | UiTone::Muted) {
                    palette.on
                } else {
                    tone_rgba(palette, *tone)
                };
                d2d_color(
                    c,
                    if pressed {
                        0.8
                    } else if hovered {
                        0.95
                    } else {
                        0.88
                    } * alpha,
                )
            } else if hovered {
                d2d_color(palette.hover, if pressed { 1.0 } else { 0.9 } * alpha)
            } else {
                d2d_color(palette.card, 0.95 * alpha)
            };
            fill_rr(ctx, area, rad, fill);
            if !*active {
                stroke_rr(ctx, area, rad, d2d_color(palette.rim1, 0.35 * alpha), 1.0);
            }
            let fg = if *disabled {
                d2d_color(palette.text, 0.35 * alpha)
            } else if *active {
                d2d_color(palette.on_fg, alpha)
            } else {
                tone_text_color(palette, *tone, alpha)
            };
            let display = match glyph {
                Some(g) => format!("{g} {label}"),
                None => label.clone(),
            };
            draw_text_aligned(
                ctx,
                &formats.body_medium,
                &display,
                area,
                fg,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
        UiNode::Toggle {
            label,
            description,
            checked,
            ..
        } => {
            let hovered = state.hover_pos.is_some_and(|p| contains(area, p));
            if hovered {
                fill_rr(ctx, area, 10.0, d2d_color(palette.hover, 0.55 * alpha));
            }
            let sw_w = 38.0;
            let sw_h = 20.0;
            let sw = RectF {
                x: area.x + area.w - sw_w - 6.0,
                y: area.y + (area.h - sw_h) * 0.5,
                w: sw_w,
                h: sw_h,
            };
            let text_w = (sw.x - area.x - 12.0).max(20.0);
            if let Some(desc) = description {
                draw_text_aligned(
                    ctx,
                    &formats.body_medium,
                    label,
                    RectF {
                        x: area.x + 6.0,
                        y: area.y + 4.0,
                        w: text_w,
                        h: 19.0,
                    },
                    d2d_color(palette.text, alpha),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                draw_text_aligned(
                    ctx,
                    &formats.body_sub,
                    desc,
                    RectF {
                        x: area.x + 6.0,
                        y: area.y + 23.0,
                        w: text_w,
                        h: 16.0,
                    },
                    d2d_color(palette.text, palette.t2 * alpha),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
            } else {
                draw_text_aligned(
                    ctx,
                    &formats.body_medium,
                    label,
                    RectF {
                        x: area.x + 6.0,
                        y: area.y,
                        w: text_w,
                        h: area.h,
                    },
                    d2d_color(palette.text, alpha),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
            }
            let track_col = if *checked {
                d2d_color(palette.on, alpha)
            } else {
                d2d_color(palette.track, alpha)
            };
            fill_rr(ctx, sw, sw_h * 0.5, track_col);
            let knob_r = 7.5;
            let knob_cx = if *checked {
                sw.x + sw.w - knob_r - 2.5
            } else {
                sw.x + knob_r + 2.5
            };
            fill_circle(
                ctx,
                knob_cx,
                sw.y + sw.h * 0.5,
                knob_r,
                d2d_color(palette.on_fg, alpha),
            );
        }
        UiNode::Progress { value, label, tone } => {
            let v = value.clamp(0.0, 1.0);
            let bar_y = if let Some(lbl) = label {
                draw_text_aligned(
                    ctx,
                    &formats.body_sub,
                    lbl,
                    RectF {
                        x: area.x,
                        y: area.y,
                        w: area.w,
                        h: 16.0,
                    },
                    d2d_color(palette.text, palette.t2 * alpha),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                area.y + 20.0
            } else {
                area.y + (area.h - 8.0).max(0.0) * 0.5
            };
            let track = RectF {
                x: area.x,
                y: bar_y,
                w: area.w,
                h: 8.0,
            };
            fill_rr(ctx, track, 4.0, d2d_color(palette.track, alpha));
            if v > 0.005 {
                let fill_col = match tone {
                    UiTone::Neutral | UiTone::Muted => palette.on,
                    _ => tone_rgba(palette, *tone),
                };
                let filled = RectF {
                    w: (track.w * v).max(8.0).min(track.w),
                    ..track
                };
                fill_rr(ctx, filled, 4.0, d2d_color(fill_col, alpha));
            }
        }
        UiNode::Slider {
            label,
            value,
            display,
            ..
        } => {
            let v = value.clamp(0.0, 1.0);
            let header = RectF {
                x: area.x,
                y: area.y,
                w: area.w,
                h: 18.0,
            };
            draw_text_aligned(
                ctx,
                &formats.body_sub,
                label,
                header,
                d2d_color(palette.text, palette.t2 * alpha),
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            if let Some(disp) = display {
                draw_text_aligned(
                    ctx,
                    &formats.body_sub,
                    disp,
                    header,
                    d2d_color(palette.text, alpha),
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                );
            }
            let hit_track = slider_track_rect(area);
            let axis = SliderAxis::new(hit_track);
            let knob_x = axis.center(v);
            let bar = RectF {
                x: hit_track.x,
                y: hit_track.y + (hit_track.h - 6.0) * 0.5,
                w: hit_track.w,
                h: 6.0,
            };
            fill_rr(ctx, bar, 3.0, d2d_color(palette.track, alpha));
            if v > 0.005 {
                fill_rr(
                    ctx,
                    RectF {
                        w: if v == 1.0 { bar.w } else { knob_x - bar.x },
                        ..bar
                    },
                    3.0,
                    d2d_color(palette.on, alpha),
                );
            }
            fill_circle(
                ctx,
                knob_x,
                bar.y + bar.h * 0.5,
                axis.radius,
                d2d_color(palette.on_fg, alpha),
            );
        }
        UiNode::Divider => {
            let line = RectF {
                x: area.x,
                y: area.y + area.h * 0.5,
                w: area.w,
                h: 1.0,
            };
            fill_rr(ctx, line, 0.5, d2d_color(palette.rim1, 0.35 * alpha));
        }
        UiNode::Spacer { .. } | UiNode::FixedSpace { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisland_core::shape::PointF;

    #[test]
    fn plugin_slider_hits_the_drawn_endpoints_and_midpoint() {
        let body = RectF {
            x: 8.0,
            y: 0.0,
            w: 224.0,
            h: 200.0,
        };
        let tab = crate::PageKey::Plugin("demo");
        let page = ExpandedRenderState {
            active_tab: tab,
            visible_tabs: vec![crate::PageKey::Home, tab],
            plugin_view: Some(PluginView::new(UiNode::slider("amount", "数量", 0.0, "0"))),
            nav_progress: 0.5,
            ..Default::default()
        };
        let zones = crate::layout_expanded_hit_zones(body, &page);
        let track = zones.plugin_sliders[0].1;
        assert_eq!(track.w, 200.0);
        for (x, value) in [(26.0, 0.0), (120.0, 0.5), (214.0, 1.0)] {
            assert_eq!(SliderAxis::new(track).center(value), x);
            let painted = PointF::new(x + page.content_slide(), track.center().y);
            let point = page.layout_point(body, painted);
            assert_eq!(zones.hit_plugin_slider(point), Some(("amount", value)));
            assert_eq!(ExpandedHitZones::plugin_slider_ratio(track, point.x), value);
        }
        for (x, value) in [(20.0, 0.0), (220.0, 1.0)] {
            let point = PointF::new(x, track.center().y);
            assert_eq!(zones.hit_plugin_slider(point), Some(("amount", value)));
        }
        assert_eq!(ExpandedHitZones::plugin_slider_ratio(track, -50.0), 0.0);
        assert_eq!(ExpandedHitZones::plugin_slider_ratio(track, 300.0), 1.0);
    }

    #[test]
    fn narrow_plugin_sliders_keep_the_knob_inside_and_preserve_travel() {
        for w in [0.0, 1.0, 2.0, 8.0, 12.0, 13.0, 13.37, 24.0] {
            let mut zones = ExpandedHitZones::default();
            let view = PluginView::new(UiNode::slider("x", "", 0.5, ""));
            let area = RectF {
                x: 10.0,
                y: 20.0,
                w,
                h: 36.0,
            };
            layout_plugin_page(area, &view, &mut zones);
            let track = zones.plugin_sliders[0].1;
            let axis = SliderAxis::new(track);
            assert!(axis.center(0.0) - axis.radius >= track.x - 1e-5);
            assert!(axis.center(1.0) + axis.radius <= track.x + w + 1e-5);
            if w <= 1.0 {
                assert!(zones.hit_plugin_slider(track.center()).is_none());
                assert!(ExpandedHitZones::plugin_slider_ratio(track, track.x).is_finite());
                continue;
            }
            for value in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let point = PointF::new(axis.center(value), track.center().y);
                let (_, actual) = zones.hit_plugin_slider(point).unwrap();
                if value == 0.0 || value == 1.0 {
                    assert_eq!(actual, value);
                } else {
                    assert!((actual - value).abs() < 1e-5);
                }
            }
        }
    }

    #[test]
    fn layout_collects_button_toggle_and_slider_hit_zones() {
        let view = PluginView::new(UiNode::column(
            8.0,
            vec![
                UiNode::titled_card(
                    "专注",
                    None,
                    UiNode::row(
                        8.0,
                        vec![
                            UiNode::accent_button("start", "开始"),
                            UiNode::button("reset", "重置"),
                        ],
                    ),
                ),
                UiNode::toggle("auto", "自动休息", true),
                UiNode::slider("mins", "时长", 0.5, "25 分钟"),
            ],
        ));
        let mut zones = ExpandedHitZones::default();
        let content = RectF {
            x: 12.0,
            y: 54.0,
            w: 616.0,
            h: 240.0,
        };
        layout_plugin_page(content, &view, &mut zones);

        assert_eq!(zones.plugin_buttons.len(), 3);
        assert_eq!(zones.plugin_sliders.len(), 1);

        let start_rect = zones
            .plugin_buttons
            .iter()
            .find(|(id, _)| id == "start")
            .unwrap()
            .1;
        assert_eq!(zones.hit_plugin_button(start_rect.center()), Some("start"));

        let slider_rect = zones.plugin_sliders[0].1;
        let mid = PointF::new(slider_rect.x + slider_rect.w * 0.5, slider_rect.center().y);
        let (id, ratio) = zones.hit_plugin_slider(mid).unwrap();
        assert_eq!(id, "mins");
        assert!((ratio - 0.5).abs() < 0.02);
    }
}
