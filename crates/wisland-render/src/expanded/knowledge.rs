use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};
use crate::home_images::HomeImages;
use crate::pages::primitives::{sliding_rect, stroke_rr};

use super::{
    ExpandedHitZones, ExpandedRenderState, contains, draw_aspect_fit_rounded, draw_text_aligned,
    fill_rounded,
};

#[derive(Clone, Debug)]
pub struct KnowledgeCardView {
    pub id: String,
    pub image_path: Option<String>,
    pub title: String,
    pub preview: String,
    pub kind_label: String,
    pub state_label: String,
    pub state_tone: CardTone,
    pub tags: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardTone {
    Neutral,
    Accent,
    Success,
    Danger,
}

pub(super) fn layout_knowledge(
    content: RectF,
    state: &ExpandedRenderState,
    zones: &mut ExpandedHitZones,
) {
    let filters = ["全部", "图片", "文档", "文字", "音频", "视频", "回收站"];
    let width = ((content.w - 6.0 * (filters.len() - 1) as f32) / filters.len() as f32)
        .clamp(1.0, 54.0);
    let mut fx = content.x;
    for f in filters {
        zones.knowledge_filters.push((
            f,
            RectF {
                x: fx,
                y: content.y,
                w: width,
                h: 26.0,
            },
        ));
        fx += width + 6.0;
    }
    let filter_h = 30.0;
    let col_gap = 10.0;
    let row_gap = 10.0;
    let card_w = (content.w - col_gap) * 0.5;
    let card_h = 92.0;
    let start_y = content.y + filter_h + 8.0;
    for (i, item) in state.knowledge_cards.iter().take(6).enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let r = RectF {
            x: content.x + col * (card_w + col_gap),
            y: start_y + row * (card_h + row_gap),
            w: card_w,
            h: card_h,
        };
        if r.y + r.h <= content.y + content.h + 4.0 {
            zones.knowledge_cards.push((item.id.clone(), r));
        }
    }
}

pub(super) fn paint_knowledge_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    images: &HomeImages,
    content: RectF,
    zones: &ExpandedHitZones,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);

    // Segmented filter bar with 165Hz elastic sliding pill (matching Stocks subtabs)
    if let (Some(&(_, first)), Some(&(_, last))) =
        (zones.knowledge_filters.first(), zones.knowledge_filters.last())
    {
        let track_r = RectF {
            x: first.x - 2.0,
            y: first.y - 2.0,
            w: (last.x + last.w - first.x) + 4.0,
            h: first.h + 4.0,
        };
        fill_rounded(ctx, track_r, 14.0, d2d_color(palette.track, alpha));
        let rects: Vec<RectF> = zones.knowledge_filters.iter().map(|(_, r)| *r).collect();
        let step_x = rects
            .get(1)
            .map_or(first.w + 6.0, |second| second.x - first.x);
        let active_pill = super::elastic_pill(
            sliding_rect(&rects, state.knowledge_filter_anim),
            step_x * state.knowledge_filter_velocity,
        );
        fill_rounded(ctx, active_pill, 13.0, d2d_color(palette.pill, alpha));
        stroke_rr(
            ctx,
            active_pill,
            13.0,
            d2d_color(palette.rim1, 0.42 * alpha),
            1.0,
        );
    }
    for &(f, r) in &zones.knowledge_filters {
        let active = state.knowledge_filter == f;
        let hov = !active && state.hover_pos.is_some_and(|p| contains(r, p));
        if hov {
            fill_rounded(ctx, r, 13.0, d2d_color(palette.hover, 0.75 * alpha));
        }
        let fg = if active {
            d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha)
        } else if hov {
            text1
        } else {
            text2
        };
        draw_text_aligned(
            ctx,
            if active { &formats.nav_bold } else { &formats.body_sub },
            f,
            r,
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let slide_dx = state.knowledge_filter_slide * 18.0;
    let body_alpha = alpha * (1.0 - state.knowledge_filter_slide.abs() * 0.35).clamp(0.45, 1.0);
    let text1 = d2d_color(palette.text, body_alpha);
    let text2 = d2d_color(palette.text, palette.t2 * body_alpha);
    let text3 = d2d_color(palette.text, palette.t3 * body_alpha);

    if state.knowledge_cards.is_empty() {
        let empty = RectF {
            x: content.x + slide_dx,
            y: content.y + 42.0,
            w: content.w,
            h: (content.h - 46.0).max(80.0),
        };
        fill_rounded(ctx, empty, 14.0, d2d_color(palette.card, 0.7 * body_alpha));
        draw_text_aligned(
            ctx,
            &formats.body_medium,
            if !state.knowledge_query.is_empty() {
                "没有匹配的材料"
            } else if state.knowledge_filter == "回收站" {
                "回收站为空"
            } else {
                "将文字、截图或文件拖入灵动岛即可收集到知识库"
            },
            empty,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    for (card, (_, base_r)) in state.knowledge_cards.iter().zip(&zones.knowledge_cards) {
        let r = &RectF {
            x: base_r.x + slide_dx,
            ..*base_r
        };
        let alpha = body_alpha;
        fill_rounded(ctx, *r, 12.0, d2d_color(palette.card, alpha));
        let mut text_rect = *r;
        if let Some(path) = &card.image_path {
            let thumb = RectF {
                x: r.x + 8.,
                y: r.y + 8.,
                w: 86.,
                h: r.h - 16.,
            };
            fill_rounded(ctx, thumb, 9., d2d_color(palette.track, alpha));
            if let Some(bitmap) = images.clips.get(path).and_then(Option::as_ref) {
                draw_aspect_fit_rounded(ctx, bitmap, thumb, 9., alpha);
            } else {
                draw_text_aligned(
                    ctx,
                    &formats.label_sm,
                    "预览不可用",
                    thumb,
                    text3,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
            text_rect.x += 92.;
            text_rect.w -= 92.;
        }
        let r = &text_rect;
        draw_text_aligned(
            ctx,
            &formats.home_track,
            &card.title,
            RectF {
                x: r.x + 12.0,
                y: r.y + 10.0,
                w: r.w - 92.0,
                h: 22.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let tone_rgba: Rgba = match card.state_tone {
            CardTone::Success => palette.down,
            CardTone::Accent => palette.on,
            CardTone::Danger => palette.up,
            CardTone::Neutral => palette.text,
        };
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            &card.state_label,
            RectF {
                x: r.x + r.w - 82.0,
                y: r.y + 10.0,
                w: 70.0,
                h: 22.0,
            },
            d2d_color(tone_rgba, alpha),
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            &card.preview,
            RectF {
                x: r.x + 12.0,
                y: r.y + 36.0,
                w: r.w - 24.0,
                h: 24.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let footer = if card.tags.is_empty() {
            card.kind_label.clone()
        } else {
            format!("{} · #{}", card.kind_label, card.tags.join(" #"))
        };
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            &footer,
            RectF {
                x: r.x + 12.0,
                y: r.y + r.h - 26.0,
                w: r.w - 24.0,
                h: 20.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }
}
