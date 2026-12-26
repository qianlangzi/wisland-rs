use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::Glyphs;

use crate::compact::d2d_color;
use crate::home_images::HomeImages;
use crate::paint::PaintContext;

use super::{
    ExpandedHitZones, ExpandedRenderState, draw_aspect_fit_rounded, draw_text_aligned, fill_rounded,
};

#[derive(Clone, Debug)]
pub struct ClipboardCardView {
    pub id: String,
    pub preview: String,
    pub is_image: bool,
    pub image_path: String,
    pub pinned: bool,
    pub time_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardTarget {
    Clear,
    Copy(String),
    Pin(String),
    Delete(String),
}

pub(super) fn layout_clipboard(
    content: RectF,
    state: &ExpandedRenderState,
    zones: &mut ExpandedHitZones,
) {
    let search = RectF {
        x: content.x + 22.0,
        y: content.y,
        w: (content.w - 118.0).max(80.0),
        h: 28.0,
    };
    zones.inline_search_btn = Some(search);
    if !state.clipboard_query.is_empty() || !state.search_ime_preedit.is_empty() {
        zones.search_clear_btn = Some(RectF {
            x: search.x + search.w - 26.0,
            y: search.y + 2.0,
            w: 24.0,
            h: 24.0,
        });
    } else if !state.clipboard_cards.is_empty() {
        zones.clipboard_clear_btn = Some(RectF {
            x: content.x + content.w - 86.0,
            y: content.y,
            w: 72.0,
            h: 28.0,
        });
    }
    let viewport = RectF {
        x: content.x,
        y: content.y + 34.0,
        w: content.w,
        h: (content.h - 34.0).max(0.0),
    };
    zones.clipboard_viewport = Some(viewport);
    let margin_l = 22.0;
    let margin_r = 26.0;
    let col_gap = 20.0;
    let row_gap = 18.0;
    let grid_w = (viewport.w - margin_l - margin_r).max(160.0);
    let card_w = (grid_w - col_gap) * 0.5;
    let card_h = (card_w * 0.82).clamp(150.0, 210.0);
    let rows = state.clipboard_cards.len().div_ceil(2);
    let total_h = if rows == 0 {
        0.0
    } else {
        rows as f32 * card_h + (rows.saturating_sub(1)) as f32 * row_gap + 12.0
    };
    let max_scroll = (total_h - viewport.h).max(0.0);
    zones.clipboard_max_scroll = max_scroll;
    let scroll = state.clipboard_scroll.clamp(0.0, max_scroll);
    for (i, item) in state.clipboard_cards.iter().enumerate() {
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
        let pin_r = RectF {
            x: r.x + r.w - 66.0,
            y: r.y + r.h - 34.0,
            w: 26.0,
            h: 26.0,
        };
        let del_r = RectF {
            x: r.x + r.w - 36.0,
            y: r.y + r.h - 34.0,
            w: 26.0,
            h: 26.0,
        };
        zones.clipboard_cards.push((item.id.clone(), r));
        zones.clipboard_pins.push((item.id.clone(), pin_r));
        zones.clipboard_deletes.push((item.id.clone(), del_r));
    }
}

pub(super) fn paint_clipboard_page(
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
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    super::knowledge::paint_search(
        paint,
        zones,
        state,
        &state.clipboard_query,
        Some("搜索剪贴板文本"),
    );
    if state.clipboard_cards.is_empty() {
        draw_text_aligned(
            ctx,
            &formats.body_medium,
            if state.clipboard_query.trim().is_empty() {
                "暂无剪贴板历史，复制文字或图片后将自动出现在此"
            } else {
                "没有匹配的文本，试试其他关键词"
            },
            zones.clipboard_viewport.unwrap_or(content),
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    // Top-right "清空" pill button matching tools.py::ClipboardPage
    if let Some(clear_r) = zones.clipboard_clear_btn {
        let hovered = state.clipboard_hover == Some(ClipboardTarget::Clear);
        let bg = if hovered {
            d2d_color(palette.hover, alpha)
        } else {
            d2d_color(palette.card, (1.15 * alpha).min(1.0))
        };
        fill_rounded(ctx, clear_r, clear_r.h * 0.5, bg);
        draw_text_aligned(
            ctx,
            &formats.icon_sm,
            &Glyphs::TRASH.to_string(),
            RectF {
                x: clear_r.x + 8.0,
                y: clear_r.y,
                w: 18.0,
                h: clear_r.h,
            },
            d2d_color(palette.text, 0.85 * alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_text_aligned(
            ctx,
            &formats.body_medium,
            "清空",
            RectF {
                x: clear_r.x + 26.0,
                y: clear_r.y,
                w: clear_r.w - 32.0,
                h: clear_r.h,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let Some(viewport) = zones.clipboard_viewport else {
        return;
    };
    let vp_clip = D2D_RECT_F {
        left: viewport.x,
        top: viewport.y,
        right: viewport.x + viewport.w,
        bottom: viewport.y + viewport.h,
    };
    unsafe {
        ctx.PushAxisAlignedClip(
            &vp_clip,
            windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }

    for ((id, r), ((_, pin_r), (_, del_r))) in zones.clipboard_cards.iter().zip(
        zones
            .clipboard_pins
            .iter()
            .zip(zones.clipboard_deletes.iter()),
    ) {
        let Some(card) = state.clipboard_cards.iter().find(|c| &c.id == id) else {
            continue;
        };
        let copied = state.clipboard_copied_id.as_deref() == Some(card.id.as_str());
        let card_hovered = matches!(
            &state.clipboard_hover,
            Some(ClipboardTarget::Copy(hid) | ClipboardTarget::Pin(hid) | ClipboardTarget::Delete(hid))
            if hid == &card.id
        );
        let card_bg = if copied {
            d2d_color(palette.pill, alpha)
        } else if card_hovered {
            d2d_color(palette.card, (1.35 * alpha).min(1.0))
        } else {
            d2d_color(palette.card, 0.85 * alpha)
        };
        fill_rounded(ctx, *r, 18.0, card_bg);

        let body = RectF {
            x: r.x + 12.0,
            y: r.y + 12.0,
            w: (r.w - 24.0).max(0.0),
            h: (r.h - 48.0).max(0.0),
        };
        if copied {
            draw_text_aligned(
                ctx,
                &formats.title_sm,
                "已复制",
                body,
                d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        } else if card.is_image {
            // Rounded thumbnail container matching ClipRow::paintEvent
            fill_rounded(ctx, body, 10.0, d2d_color(palette.track, alpha));
            if let Some(bmp) = images.clips.get(&card.image_path).and_then(|v| v.as_ref()) {
                draw_aspect_fit_rounded(ctx, bmp, body, 10.0, alpha);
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
        } else {
            draw_text_aligned(
                ctx,
                &formats.clip_body,
                &card.preview,
                body,
                text1,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }

        // Footer: HH:MM timestamp on left, Pin & Delete icon buttons on right
        draw_text_aligned(
            ctx,
            &formats.home_number,
            &card.time_label,
            RectF {
                x: r.x + 14.0,
                y: r.y + r.h - 34.0,
                w: 80.0,
                h: 26.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        let pin_hot = state.clipboard_hover == Some(ClipboardTarget::Pin(card.id.clone()));
        let del_hot = state.clipboard_hover == Some(ClipboardTarget::Delete(card.id.clone()));
        let pin_glyph = if card.pinned {
            Glyphs::PIN
        } else {
            Glyphs::UNPIN
        };
        for (btn, glyph, hot, base_alpha) in [
            (
                *pin_r,
                pin_glyph,
                pin_hot,
                if card.pinned { 0.9 } else { 0.4 },
            ),
            (*del_r, Glyphs::CLOSE, del_hot, 0.4),
        ] {
            if hot {
                let c = btn.center();
                unsafe {
                    if let Ok(b) = ctx.CreateSolidColorBrush(&d2d_color(palette.hover, alpha), None)
                    {
                        ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: c.x, y: c.y },
                                radiusX: btn.w * 0.5,
                                radiusY: btn.h * 0.5,
                            },
                            &b,
                        );
                    }
                }
            }
            let glyph_alpha = if hot { 1.0 } else { base_alpha } * alpha;
            draw_text_aligned(
                ctx,
                &formats.icon_xs,
                &glyph.to_string(),
                btn,
                d2d_color(palette.text, glyph_alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }

    // Slim right-side scrollbar thumb when scrollable
    if zones.clipboard_max_scroll > 1.0 && viewport.h > 24.0 {
        let total_h = viewport.h + zones.clipboard_max_scroll;
        let thumb_h = ((viewport.h / total_h) * viewport.h).clamp(28.0, viewport.h - 8.0);
        let ratio = (state.clipboard_scroll / zones.clipboard_max_scroll).clamp(0.0, 1.0);
        let thumb_y = viewport.y + 4.0 + ratio * (viewport.h - thumb_h - 8.0);
        let thumb = RectF {
            x: viewport.x + viewport.w - 8.0,
            y: thumb_y,
            w: 5.0,
            h: thumb_h,
        };
        fill_rounded(ctx, thumb, 2.5, d2d_color(palette.text, 0.28 * alpha));
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }
}
