use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::Palette;

use crate::compact::{TextFormats, d2d_color};

use super::{ExpandedHitZones, ExpandedRenderState, contains, draw_text_aligned, fill_rounded};

#[derive(Clone, Debug, Default)]
pub struct TranslatePageView {
    pub platform_label: String,
    pub target_lang: String,
    pub source_text: String,
    pub result_text: String,
    pub busy: bool,
    pub can_copy: bool,
}

fn translate_cards(content: RectF) -> (RectF, RectF) {
    // Source & Result cards
    let card_h = ((content.h - 48.0) * 0.5).max(80.0);
    let src_r = RectF {
        x: content.x,
        y: content.y + 38.0,
        w: content.w,
        h: card_h,
    };
    let dst_r = RectF {
        x: content.x,
        y: src_r.y + card_h + 10.0,
        w: content.w,
        h: card_h,
    };
    (src_r, dst_r)
}

pub(super) fn layout_translate(
    content: RectF,
    state: &ExpandedRenderState,
    zones: &mut ExpandedHitZones,
) {
    let (source, result) = translate_cards(content);
    zones.translate_source = Some(source);
    if state.translate.can_copy {
        zones.translate_copy_btn = Some(RectF {
            x: result.x + result.w - 84.0,
            y: result.y + 8.0,
            w: 76.0,
            h: 25.0,
        });
    }
    zones.translate_clip_btn = Some(RectF {
        x: content.x + content.w - 104.0,
        y: content.y,
        w: 104.0,
        h: 28.0,
    });
}

pub(super) fn paint_translate_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    zones: &ExpandedHitZones,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    // Header row: platform badge + target language + Translate Clipboard button
    let badge_r = RectF {
        x: content.x,
        y: content.y,
        w: 220.0,
        h: 28.0,
    };
    fill_rounded(ctx, badge_r, 14.0, d2d_color(palette.card, alpha));
    let header_txt = format!(
        "{} → {}",
        state.translate.platform_label, state.translate.target_lang
    );
    draw_text_aligned(
        ctx,
        &formats.body_sub,
        &header_txt,
        RectF {
            x: badge_r.x + 12.0,
            y: badge_r.y,
            w: badge_r.w - 24.0,
            h: badge_r.h,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    if let Some(btn) = zones.translate_clip_btn {
        let hov = state.hover_pos.is_some_and(|p| contains(btn, p));
        let btn_a = if hov {
            if state.pointer_down { 0.82 } else { 1.0 }
        } else {
            0.90
        };
        fill_rounded(ctx, btn, 14.0, d2d_color(palette.on, btn_a * alpha));
        draw_text_aligned(
            ctx,
            &formats.nav_bold,
            if state.translate.busy {
                "翻译中…"
            } else {
                "翻译剪贴板"
            },
            btn,
            d2d_color(palette.on_fg, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let (src_r, dst_r) = translate_cards(content);
    let src_hov = state.hover_pos.is_some_and(|p| contains(src_r, p));
    fill_rounded(
        ctx,
        src_r,
        12.0,
        d2d_color(if src_hov { palette.hover } else { palette.card }, 0.88 * alpha),
    );
    fill_rounded(ctx, dst_r, 12.0, d2d_color(palette.card, alpha));

    let src_display = if state.translate.source_text.is_empty() {
        "点击输入原文，或使用右上角的「翻译剪贴板」"
    } else {
        state.translate.source_text.as_str()
    };
    let dst_display = if state.translate.result_text.is_empty() {
        "译文将显示在这里"
    } else {
        state.translate.result_text.as_str()
    };
    draw_text_aligned(
        ctx,
        &formats.body_medium,
        src_display,
        RectF {
            x: src_r.x + 14.0,
            y: src_r.y + 10.0,
            w: src_r.w - 28.0,
            h: src_r.h - 20.0,
        },
        if state.translate.source_text.is_empty() {
            text3
        } else {
            text2
        },
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_text_aligned(
        ctx,
        &formats.body_medium,
        dst_display,
        RectF {
            x: dst_r.x + 14.0,
            y: dst_r.y + 10.0,
            w: dst_r.w
                - if zones.translate_copy_btn.is_some() {
                    104.0
                } else {
                    28.0
                },
            h: dst_r.h - 20.0,
        },
        if state.translate.result_text.is_empty() {
            text3
        } else {
            text1
        },
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    if let Some(button) = zones.translate_copy_btn {
        fill_rounded(ctx, button, 12.0, d2d_color(palette.on, alpha));
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            "复制译文",
            button,
            d2d_color(palette.on_fg, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}
