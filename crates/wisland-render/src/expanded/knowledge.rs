use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Glyphs, Rgba};

use crate::compact::d2d_color;
use crate::d2d::solid_brush;
use crate::home_images::HomeImages;
use crate::pages::primitives::{sliding_rect, stroke_rr};
use crate::paint::PaintContext;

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

fn search_expanded(state: &ExpandedRenderState) -> bool {
    state.search_focus.is_some() || !state.knowledge_query.is_empty()
}

pub(super) fn layout_knowledge(
    content: RectF,
    state: &ExpandedRenderState,
    zones: &mut ExpandedHitZones,
) {
    let filters = ["全部", "图片", "文档", "文字", "音频", "视频", "回收站"];
    let expanded = search_expanded(state);
    let search_w = if expanded { 188.0 } else { 28.0 };
    let search_h = 28.0;
    let search_r = RectF {
        x: content.x + content.w - search_w,
        y: content.y,
        w: search_w,
        h: search_h,
    };
    zones.inline_search_btn = Some(search_r);
    if expanded {
        zones.search_clear_btn = Some(RectF {
            x: search_r.x + search_r.w - 26.0,
            y: search_r.y + 2.0,
            w: 24.0,
            h: 24.0,
        });
    }

    let filter_avail = (search_r.x - 10.0 - content.x).max(120.0);
    let gap = if expanded { 4.0 } else { 6.0 };
    let width = ((filter_avail - gap * (filters.len() - 1) as f32) / filters.len() as f32)
        .clamp(36.0, 54.0);
    let mut fx = content.x + 2.0;
    for f in filters {
        zones.knowledge_filters.push((
            f,
            RectF {
                x: fx,
                y: content.y + 1.0,
                w: width,
                h: 26.0,
            },
        ));
        fx += width + gap;
    }

    // Exact Clipboard-page grid geometry & proportions (margin 22/26, gap 20/18, ratio 0.82)
    let banner_h = if state.knowledge_banner.is_some() {
        zones.knowledge_banner_btn = Some(RectF {
            x: content.x + content.w - 86.0,
            y: content.y + 42.0,
            w: 64.0,
            h: 22.0,
        });
        40.0
    } else {
        zones.knowledge_banner_btn = None;
        0.0
    };
    let viewport = RectF {
        x: content.x,
        y: content.y + 36.0 + banner_h,
        w: content.w,
        h: (content.h - 36.0 - banner_h).max(0.0),
    };
    zones.knowledge_viewport = Some(viewport);

    let margin_l = 22.0;
    let margin_r = 26.0;
    let col_gap = 20.0;
    let row_gap = 18.0;
    let grid_w = (viewport.w - margin_l - margin_r).max(160.0);
    let card_w = (grid_w - col_gap) * 0.5;
    let card_h = (card_w * 0.82).clamp(150.0, 210.0);
    let rows = state.knowledge_cards.len().div_ceil(2);
    let total_h = if rows == 0 {
        0.0
    } else {
        rows as f32 * card_h + (rows.saturating_sub(1)) as f32 * row_gap + 12.0
    };
    let max_scroll = (total_h - viewport.h).max(0.0);
    zones.knowledge_max_scroll = max_scroll;
    let scroll = state.knowledge_scroll.clamp(0.0, max_scroll);

    for (i, item) in state.knowledge_cards.iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let r = RectF {
            x: viewport.x + margin_l + col * (card_w + col_gap),
            y: viewport.y + 2.0 + row * (card_h + row_gap) - scroll,
            w: card_w,
            h: card_h,
        };
        if r.y + r.h < viewport.y - 4.0 || r.y > viewport.y + viewport.h + 4.0 {
            continue;
        }
        zones.knowledge_cards.push((item.id.clone(), r));
    }
}

fn draw_text_top_clipped(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: RectF,
    color: D2D1_COLOR_F,
) {
    if text.is_empty() || rect.w <= 1.0 || rect.h <= 1.0 {
        return;
    }
    let d2d_r = D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        if let Some(brush) = solid_brush(ctx, &color) {
            ctx.DrawText(
                &wide,
                fmt,
                &d2d_r,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }
}

pub(super) fn paint_search(
    paint: PaintContext<'_>,
    zones: &ExpandedHitZones,
    state: &ExpandedRenderState,
    query: &str,
    placeholder: Option<&str>,
) {
    let PaintContext {
        ctx,
        formats,
        palette,
        alpha,
    } = paint;
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    // Inline expandable search bar on the same row as secondary filters
    if let Some(sr) = zones.inline_search_btn {
        let expanded = placeholder.is_some() || search_expanded(state);
        let hov = state.hover_pos.is_some_and(|p| contains(sr, p));
        fill_rounded(
            ctx,
            sr,
            14.0,
            d2d_color(
                if state.search_focus.is_some() || hov {
                    palette.hover
                } else {
                    palette.card
                },
                (if state.search_focus.is_some() {
                    0.95
                } else {
                    0.88
                }) * alpha,
            ),
        );
        stroke_rr(
            ctx,
            sr,
            14.0,
            d2d_color(
                palette.text,
                (if state.search_focus.is_some() {
                    0.28
                } else if hov {
                    0.20
                } else {
                    0.12
                }) * alpha,
            ),
            1.0,
        );
        if expanded {
            draw_text_aligned(
                ctx,
                &formats.icon_sm,
                &Glyphs::SEARCH.to_string(),
                RectF {
                    x: sr.x + 6.0,
                    y: sr.y,
                    w: 20.0,
                    h: sr.h,
                },
                if state.search_focus.is_some() {
                    text1
                } else {
                    text2
                },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            let query_rect = RectF {
                x: sr.x + 28.0,
                y: sr.y,
                w: (sr.w - 54.0).max(20.0),
                h: sr.h,
            };
            let (display, color) = if state.search_focus.is_some() {
                if query.is_empty() && state.search_ime_preedit.is_empty() {
                    ("▏".to_owned(), text1)
                } else {
                    (
                        format!("{}{}▏", query, state.search_ime_preedit),
                        if state.search_select_all {
                            d2d_color(palette.on, alpha)
                        } else {
                            text1
                        },
                    )
                }
            } else if query.is_empty() {
                (placeholder.unwrap_or_default().to_owned(), text3)
            } else {
                (query.to_owned(), text1)
            };
            draw_text_aligned(
                ctx,
                &formats.body_sub,
                &display,
                query_rect,
                color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            if let Some(clr) = zones.search_clear_btn {
                let clr_hov = state.hover_pos.is_some_and(|p| contains(clr, p));
                if clr_hov {
                    fill_rounded(ctx, clr, 12.0, d2d_color(palette.card, 0.9 * alpha));
                }
                draw_text_aligned(
                    ctx,
                    &formats.body_sub,
                    "×",
                    clr,
                    if clr_hov { text1 } else { text3 },
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
        } else {
            draw_text_aligned(
                ctx,
                &formats.icon_sm,
                &Glyphs::SEARCH.to_string(),
                sr,
                if hov { text1 } else { text2 },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }
}

pub(super) fn paint_knowledge_page(
    paint: PaintContext<'_>,
    images: &HomeImages,
    content: RectF,
    zones: &ExpandedHitZones,
    state: &ExpandedRenderState,
) {
    let PaintContext {
        ctx,
        formats,
        palette,
        alpha,
    } = paint;
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);

    // Segmented filter bar with 165Hz elastic sliding pill
    if let (Some(&(_, first)), Some(&(_, last))) = (
        zones.knowledge_filters.first(),
        zones.knowledge_filters.last(),
    ) {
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
            if active {
                &formats.nav_bold
            } else {
                &formats.body_sub
            },
            f,
            r,
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    paint_search(paint, zones, state, &state.knowledge_query, None);

    let slide_dx = state.knowledge_filter_slide * 18.0;
    let body_alpha = alpha * (1.0 - state.knowledge_filter_slide.abs() * 0.35).clamp(0.45, 1.0);
    let text1 = d2d_color(palette.text, body_alpha);
    let text2 = d2d_color(palette.text, palette.t2 * body_alpha);
    let text3 = d2d_color(palette.text, palette.t3 * body_alpha);

    let Some(viewport) = zones.knowledge_viewport else {
        return;
    };

    if let Some((msg, btn_label)) = &state.knowledge_banner {
        let banner_r = RectF {
            x: content.x + 2.0,
            y: content.y + 36.0,
            w: (content.w - 4.0).max(120.0),
            h: 34.0,
        };
        fill_rounded(ctx, banner_r, 12.0, d2d_color(palette.card, 0.90 * alpha));
        stroke_rr(
            ctx,
            banner_r,
            12.0,
            d2d_color(palette.on, 0.28 * alpha),
            1.0,
        );
        draw_text_aligned(
            ctx,
            &formats.label_sm,
            msg,
            RectF {
                x: banner_r.x + 12.0,
                y: banner_r.y,
                w: (banner_r.w - 92.0).max(60.0),
                h: banner_r.h,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        if let Some(btn_r) = zones.knowledge_banner_btn {
            let hov = state.hover_pos.is_some_and(|p| contains(btn_r, p));
            fill_rounded(
                ctx,
                btn_r,
                11.0,
                d2d_color(
                    if hov { palette.on } else { palette.track },
                    (if hov { 0.92 } else { 1.0 }) * alpha,
                ),
            );
            draw_text_aligned(
                ctx,
                &formats.label_sm,
                btn_label,
                btn_r,
                if hov {
                    d2d_color(Rgba::rgb(0xffffff), alpha)
                } else {
                    text1
                },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }

    if state.knowledge_cards.is_empty() {
        draw_text_aligned(
            ctx,
            &formats.body_medium,
            if !state.knowledge_query.is_empty() {
                "没有匹配的知识材料"
            } else if state.knowledge_filter == "回收站" {
                "回收站为空"
            } else {
                "将文字、截图或文件拖入灵动岛即可收集到知识库"
            },
            viewport,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    let vp_clip = D2D_RECT_F {
        left: viewport.x,
        top: viewport.y,
        right: viewport.x + viewport.w,
        bottom: viewport.y + viewport.h,
    };
    unsafe {
        ctx.PushAxisAlignedClip(&vp_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    for (id, base_r) in &zones.knowledge_cards {
        let Some(card) = state.knowledge_cards.iter().find(|c| &c.id == id) else {
            continue;
        };
        let r = RectF {
            x: base_r.x + slide_dx,
            ..*base_r
        };
        let hovered = state.hover_pos.is_some_and(|p| contains(*base_r, p));
        let card_bg = if hovered {
            d2d_color(palette.card, (1.35 * body_alpha).min(1.0))
        } else {
            d2d_color(palette.card, 0.85 * body_alpha)
        };
        fill_rounded(ctx, r, 18.0, card_bg);

        let body = RectF {
            x: r.x + 12.0,
            y: r.y + 12.0,
            w: (r.w - 24.0).max(0.0),
            h: (r.h - 48.0).max(0.0),
        };
        let tone_rgba: Rgba = match card.state_tone {
            CardTone::Success => palette.down,
            CardTone::Accent => palette.on,
            CardTone::Danger => palette.up,
            CardTone::Neutral => palette.text,
        };

        if let Some(path) = &card.image_path {
            // Exact Clipboard image card layout: full-body rounded thumbnail + clean single-line footer
            fill_rounded(ctx, body, 10.0, d2d_color(palette.track, body_alpha));
            if let Some(bitmap) = images.clips.get(path).and_then(Option::as_ref) {
                draw_aspect_fit_rounded(ctx, bitmap, body, 10.0, body_alpha);
            } else {
                draw_text_aligned(
                    ctx,
                    &formats.body_sub,
                    "图片预览不可用",
                    body,
                    text3,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
            draw_text_aligned(
                ctx,
                &formats.body_sub,
                &card.title,
                RectF {
                    x: r.x + 14.0,
                    y: r.y + r.h - 34.0,
                    w: (r.w - 94.0).max(40.0),
                    h: 26.0,
                },
                if hovered { text1 } else { text2 },
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            draw_text_aligned(
                ctx,
                &formats.label_sm,
                if hovered {
                    "↗ 打开"
                } else {
                    &card.state_label
                },
                RectF {
                    x: r.x + r.w - 78.0,
                    y: r.y + r.h - 34.0,
                    w: 64.0,
                    h: 26.0,
                },
                if hovered {
                    text1
                } else {
                    d2d_color(tone_rgba, 0.78 * body_alpha)
                },
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        } else {
            // Exact Clipboard text card layout: title + clean multi-line clip_body + single-line footer
            draw_text_aligned(
                ctx,
                &formats.home_track,
                &card.title,
                RectF {
                    x: body.x + 2.0,
                    y: body.y,
                    w: (body.w - 4.0).max(20.0),
                    h: 22.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            draw_text_top_clipped(
                ctx,
                &formats.clip_body,
                &card.preview,
                RectF {
                    x: body.x + 2.0,
                    y: body.y + 28.0,
                    w: (body.w - 4.0).max(20.0),
                    h: (body.h - 30.0).max(20.0),
                },
                text2,
            );
            let footer = if card.tags.is_empty() {
                card.kind_label.clone()
            } else {
                format!("{} · #{}", card.kind_label, card.tags.join(" #"))
            };
            draw_text_aligned(
                ctx,
                &formats.label_sm,
                &footer,
                RectF {
                    x: r.x + 14.0,
                    y: r.y + r.h - 34.0,
                    w: (r.w - 94.0).max(40.0),
                    h: 26.0,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            draw_text_aligned(
                ctx,
                &formats.label_sm,
                if hovered {
                    if state.knowledge_is_obsidian {
                        "↗ Obsidian"
                    } else {
                        "↗ 打开"
                    }
                } else {
                    &card.state_label
                },
                RectF {
                    x: r.x + r.w - 78.0,
                    y: r.y + r.h - 34.0,
                    w: 64.0,
                    h: 26.0,
                },
                if hovered {
                    text1
                } else {
                    d2d_color(tone_rgba, 0.78 * body_alpha)
                },
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        }
    }

    // Slim right-side scrollbar thumb matching ClipboardPage
    if zones.knowledge_max_scroll > 1.0 && viewport.h > 24.0 {
        let total_h = viewport.h + zones.knowledge_max_scroll;
        let thumb_h = ((viewport.h / total_h) * viewport.h).clamp(28.0, viewport.h - 8.0);
        let ratio = (state.knowledge_scroll / zones.knowledge_max_scroll).clamp(0.0, 1.0);
        let thumb_y = viewport.y + 4.0 + ratio * (viewport.h - thumb_h - 8.0);
        let thumb = RectF {
            x: viewport.x + viewport.w - 8.0,
            y: thumb_y,
            w: 5.0,
            h: thumb_h,
        };
        fill_rounded(ctx, thumb, 2.5, d2d_color(palette.text, 0.28 * body_alpha));
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }
}
