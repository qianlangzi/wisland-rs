use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Glyphs, Palette, kind_color};

use crate::brand::{BrandIcons, paint_kind_icon};
use crate::compact::{TextFormats, d2d_color};
use crate::expanded::ExpandedRenderState;

use super::primitives::{draw_txt, fill_rr, is_hovered, stroke_rr};

#[derive(Clone, Debug)]
pub struct MessageHistoryRow {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub time_label: String,
}

pub(crate) fn message_actions(content: RectF) -> (RectF, RectF) {
    let y = content.y + 92.0;
    let clear = RectF {
        x: content.x + content.w - 86.0,
        y: y + 1.0,
        w: 86.0,
        h: 26.0,
    };
    (
        RectF {
            x: clear.x - 34.0,
            y,
            w: 28.0,
            h: 28.0,
        },
        clear,
    )
}

/// Top AppTile row (h=84, r=18, 30x30 brand PNG chip, 22px bold count)
/// + action bar (+ & 全部已读) + HistoryList (h=30 per row, 18x18 brand PNG chip).
pub fn paint_messages_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    brands: &BrandIcons,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    let count = state.m4.msg_counts.len().clamp(1, 6);
    let gap = 8.0;
    let slot = (content.w - gap * (count as f32 - 1.0)) / count as f32;
    for (i, (kind, name, unread)) in state.m4.msg_counts.iter().take(6).enumerate() {
        let r = RectF {
            x: content.x + i as f32 * (slot + gap),
            y: content.y,
            w: slot,
            h: 84.0,
        };
        let hov = is_hovered(state, r);
        fill_rr(ctx, r, 18.0, d2d_color(palette.card, alpha));
        if hov {
            fill_rr(
                ctx,
                r,
                18.0,
                d2d_color(
                    palette.hover,
                    if state.pointer_down { 1.0 } else { 0.8 } * alpha,
                ),
            );
            stroke_rr(ctx, r, 18.0, d2d_color(palette.rim1, 0.45 * alpha), 1.0);
        }
        let icon_r = RectF {
            x: r.x + 8.0,
            y: r.y + 12.0,
            w: 26.0,
            h: 26.0,
        };
        paint_kind_icon(ctx, brands, icon_r, kind, alpha);
        draw_txt(
            ctx,
            if kind == "dsh" {
                &formats.body_sub
            } else {
                &formats.nav_bold
            },
            name,
            RectF {
                x: icon_r.x + icon_r.w + 5.0,
                y: icon_r.y,
                w: (r.w - 44.0).max(20.0),
                h: 26.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let col = if *unread > 0 {
            d2d_color(kind_color(kind), alpha)
        } else {
            text3
        };
        draw_txt(
            ctx,
            &formats.num_big,
            &unread.to_string(),
            RectF {
                x: r.x + 14.0,
                y: r.y + 46.0,
                w: r.w - 28.0,
                h: 30.0,
            },
            col,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        if let Some(last) = state.m4.msg_history.iter().find(|h| h.kind == *kind) {
            draw_txt(
                ctx,
                &formats.label_sm,
                &last.time_label,
                RectF {
                    x: r.x + 14.0,
                    y: r.y + 46.0,
                    w: r.w - 26.0,
                    h: 30.0,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        }
    }

    let (add_r, clear_r) = message_actions(content);
    fill_rr(ctx, clear_r, 13.0, d2d_color(palette.card, alpha));
    draw_txt(
        ctx,
        &formats.body_sub,
        "全部已读",
        clear_r,
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.icon_sm,
        &Glyphs::ADD.to_string(),
        add_r,
        text2,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // History list (h=30 per row, directly on glass)
    let list_y = content.y + 126.0;
    if state.m4.msg_history.is_empty() {
        draw_txt(
            ctx,
            &formats.body_sub,
            "暂无",
            RectF {
                x: content.x,
                y: list_y,
                w: content.w,
                h: (content.h - 126.0).max(40.0),
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    let mut y = list_y;
    for row in state.m4.msg_history.iter().take(6) {
        if y + 30.0 > content.y + content.h + 2.0 {
            break;
        }
        paint_kind_icon(
            ctx,
            brands,
            RectF {
                x: content.x + 3.0,
                y: y + 6.0,
                w: 18.0,
                h: 18.0,
            },
            &row.kind,
            alpha,
        );
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.title,
            RectF {
                x: content.x + 26.0,
                y,
                w: 76.0,
                h: 30.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.body,
            RectF {
                x: content.x + 104.0,
                y,
                w: (content.w - 172.0).max(60.0),
                h: 30.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            &row.time_label,
            RectF {
                x: content.x + content.w - 64.0,
                y,
                w: 60.0,
                h: 30.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        y += 30.0;
    }
}
