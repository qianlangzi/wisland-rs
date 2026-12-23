use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT,
    ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, IDWriteTextFormat,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};
use crate::d2d::solid_brush;
use crate::pages::fill_circle;

use super::{ExpandedHitZones, ExpandedRenderState, contains, draw_text_aligned, fill_rounded};

#[derive(Clone, Debug)]
pub struct TranslatePageView {
    pub engine_id: String,
    pub engine_label: String,
    pub engine_used: Option<String>,
    pub source_lang_code: String,
    pub source_lang_label: String,
    pub target_lang_code: String,
    pub target_lang_label: String,
    pub detected_lang: Option<String>,
    pub effective_target: Option<String>,
    pub source_text: String,
    pub result_text: String,
    pub phonetic: Option<String>,
    pub dict_lines: Vec<String>,
    pub editing: bool,
    pub select_all: bool,
    pub ime_preedit: String,
    pub busy: bool,
    pub can_copy: bool,
    pub copied: bool,
    pub result_scroll: f32,
}

impl Default for TranslatePageView {
    fn default() -> Self {
        Self {
            engine_id: "auto".into(),
            engine_label: "自动".into(),
            engine_used: None,
            source_lang_code: "auto".into(),
            source_lang_label: "自动检测".into(),
            target_lang_code: "zh-CN".into(),
            target_lang_label: "简体中文".into(),
            detected_lang: None,
            effective_target: None,
            source_text: String::new(),
            result_text: String::new(),
            phonetic: None,
            dict_lines: Vec::new(),
            editing: false,
            select_all: false,
            ime_preedit: String::new(),
            busy: false,
            can_copy: false,
            copied: false,
            result_scroll: 0.0,
        }
    }
}

fn translate_cards(content: RectF) -> (RectF, RectF) {
    let body_h = (content.h - 48.0).max(160.0);
    let src_h = (body_h * 0.40).clamp(88.0, 120.0);
    let dst_h = (body_h - src_h - 10.0).max(100.0);
    let src_r = RectF {
        x: content.x,
        y: content.y + 38.0,
        w: content.w,
        h: src_h,
    };
    let dst_r = RectF {
        x: content.x,
        y: src_r.y + src_h + 10.0,
        w: content.w,
        h: dst_h,
    };
    (src_r, dst_r)
}

fn header_rects(content: RectF) -> (RectF, RectF, RectF, RectF, RectF) {
    let lang_w = 248.0_f32.min((content.w - 224.0).max(180.0));
    let swap_w = 28.0;
    let half_w = (lang_w - swap_w) * 0.5;
    let src_btn = RectF {
        x: content.x,
        y: content.y,
        w: half_w,
        h: 28.0,
    };
    let swap_btn = RectF {
        x: src_btn.x + half_w,
        y: content.y,
        w: swap_w,
        h: 28.0,
    };
    let dst_btn = RectF {
        x: swap_btn.x + swap_w,
        y: content.y,
        w: half_w,
        h: 28.0,
    };
    let engine_btn = RectF {
        x: content.x + lang_w + 8.0,
        y: content.y,
        w: 102.0,
        h: 28.0,
    };
    let clip_btn = RectF {
        x: content.x + content.w - 104.0,
        y: content.y,
        w: 104.0,
        h: 28.0,
    };
    (src_btn, swap_btn, dst_btn, engine_btn, clip_btn)
}

fn result_main_height(dst_r: RectF, tr: &TranslatePageView) -> f32 {
    let has_dict = !tr.dict_lines.is_empty();
    let has_phonetic = tr.phonetic.as_ref().is_some_and(|p| !p.is_empty());
    let dict_h = if has_dict {
        (tr.dict_lines.len().min(3) as f32) * 18.0 + 10.0
    } else {
        0.0
    };
    let phonetic_h = if has_phonetic { 18.0 } else { 0.0 };
    let body_avail_h = (dst_r.h - 42.0).max(24.0);
    (body_avail_h - dict_h - phonetic_h).max(24.0)
}

fn estimate_wrapped_height(text: &str, max_width: f32) -> f32 {
    if text.is_empty() || max_width <= 20.0 {
        return 0.0;
    }
    let mut lines = 0usize;
    for para in text.split('\n') {
        let mut line_w = 0.0_f32;
        let mut para_lines = 1usize;
        for ch in para.chars() {
            let cw = if ch.is_ascii() { 7.6 } else { 13.8 };
            if line_w + cw > max_width && line_w > 0.0 {
                para_lines += 1;
                line_w = cw;
            } else {
                line_w += cw;
            }
        }
        lines += para_lines;
    }
    lines as f32 * 20.0 + 6.0
}

pub(super) fn layout_translate(
    content: RectF,
    state: &ExpandedRenderState,
    zones: &mut ExpandedHitZones,
) {
    let (src_btn, swap_btn, dst_btn, engine_btn, clip_btn) = header_rects(content);
    zones.translate_src_lang_btn = Some(src_btn);
    zones.translate_swap_btn = Some(swap_btn);
    zones.translate_dst_lang_btn = Some(dst_btn);
    zones.translate_engine_btn = Some(engine_btn);
    zones.translate_clip_btn = Some(clip_btn);

    let (source, result) = translate_cards(content);
    zones.translate_source = Some(source);
    zones.translate_result = Some(result);
    if !state.translate.source_text.trim().is_empty() && !state.translate.busy {
        zones.translate_submit_btn = Some(RectF {
            x: source.x + source.w - 64.0,
            y: source.y + 6.0,
            w: 54.0,
            h: 22.0,
        });
    }
    if state.translate.can_copy {
        zones.translate_copy_btn = Some(RectF {
            x: result.x + result.w - 82.0,
            y: result.y + 8.0,
            w: 72.0,
            h: 24.0,
        });
    }
    let main_h = result_main_height(result, &state.translate);
    let content_h =
        estimate_wrapped_height(&state.translate.result_text, (result.w - 28.0).max(40.0));
    zones.translate_result_max_scroll = (content_h - main_h).max(0.0);
}

fn engine_dot_color(engine_id: &str) -> Rgba {
    match engine_id {
        "google" => Rgba::rgb(0x34D399),
        "bing" => Rgba::rgb(0x38BDF8),
        "mymemory" => Rgba::rgb(0xFBBF24),
        _ => Rgba::rgb(0x60CDFF),
    }
}

fn stroke_rounded(
    ctx: &ID2D1DeviceContext,
    rect: RectF,
    radius: f32,
    color: D2D1_COLOR_F,
    width: f32,
) {
    if let Some(brush) = solid_brush(ctx, &color) {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.x + width * 0.5,
                top: rect.y + width * 0.5,
                right: rect.x + rect.w - width * 0.5,
                bottom: rect.y + rect.h - width * 0.5,
            },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            ctx.DrawRoundedRectangle(&rr, &brush, width, None);
        }
    }
}

fn draw_text_top_clipped(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    clip_rect: RectF,
    scroll_y: f32,
    color: D2D1_COLOR_F,
) {
    if text.is_empty() || clip_rect.w <= 1.0 || clip_rect.h <= 1.0 {
        return;
    }
    let clip = D2D_RECT_F {
        left: clip_rect.x,
        top: clip_rect.y,
        right: clip_rect.x + clip_rect.w,
        bottom: clip_rect.y + clip_rect.h,
    };
    let layout = D2D_RECT_F {
        left: clip_rect.x,
        top: clip_rect.y - scroll_y,
        right: clip_rect.x + clip_rect.w,
        bottom: clip_rect.y + clip_rect.h + 1200.0,
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        if let Some(brush) = solid_brush(ctx, &color) {
            ctx.DrawText(
                &wide,
                fmt,
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        ctx.PopAxisAlignedClip();
    }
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
    let tr = &state.translate;

    let (src_btn, swap_btn, dst_btn, engine_btn, clip_btn) = header_rects(content);

    // Unified language selector pill: [自动检测 | ⇄ | 简体中文]
    let lang_pill = RectF {
        x: src_btn.x,
        y: src_btn.y,
        w: dst_btn.x + dst_btn.w - src_btn.x,
        h: 28.0,
    };
    fill_rounded(ctx, lang_pill, 14.0, d2d_color(palette.card, alpha));

    for (rect, label, is_swap) in [
        (src_btn, tr.source_lang_label.as_str(), false),
        (swap_btn, "⇄", true),
        (dst_btn, tr.target_lang_label.as_str(), false),
    ] {
        let hov = state.hover_pos.is_some_and(|p| contains(rect, p));
        if hov {
            fill_rounded(
                ctx,
                RectF {
                    x: rect.x + 2.0,
                    y: rect.y + 2.0,
                    w: rect.w - 4.0,
                    h: rect.h - 4.0,
                },
                12.0,
                d2d_color(palette.hover, alpha),
            );
        }
        draw_text_aligned(
            ctx,
            if is_swap {
                &formats.body_medium
            } else {
                &formats.body_sub
            },
            label,
            rect,
            if is_swap || hov { text1 } else { text2 },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    // Engine selector pill with status dot
    let eng_hov = state.hover_pos.is_some_and(|p| contains(engine_btn, p));
    fill_rounded(
        ctx,
        engine_btn,
        14.0,
        d2d_color(if eng_hov { palette.hover } else { palette.card }, alpha),
    );
    fill_circle(
        ctx,
        engine_btn.x + 14.0,
        engine_btn.y + engine_btn.h * 0.5,
        3.5,
        d2d_color(engine_dot_color(&tr.engine_id), alpha),
    );
    draw_text_aligned(
        ctx,
        &formats.body_sub,
        &tr.engine_label,
        RectF {
            x: engine_btn.x + 23.0,
            y: engine_btn.y,
            w: engine_btn.w - 29.0,
            h: engine_btn.h,
        },
        if eng_hov { text1 } else { text2 },
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Primary glass pill button: Translate Clipboard
    let clip_hov = state.hover_pos.is_some_and(|p| contains(clip_btn, p));
    let clip_fill = if clip_hov {
        if state.pointer_down {
            d2d_color(palette.card, 0.95 * alpha)
        } else {
            d2d_color(palette.hover, alpha)
        }
    } else {
        d2d_color(palette.card, alpha)
    };
    fill_rounded(ctx, clip_btn, 14.0, clip_fill);
    stroke_rounded(
        ctx,
        clip_btn,
        14.0,
        d2d_color(palette.text, (if clip_hov { 0.24 } else { 0.14 }) * alpha),
        1.0,
    );
    draw_text_aligned(
        ctx,
        &formats.body_sub,
        if tr.busy {
            "翻译中…"
        } else {
            "翻译剪贴板"
        },
        clip_btn,
        if clip_hov { text1 } else { text2 },
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // Source & Result cards
    let (src_r, dst_r) = translate_cards(content);
    let src_hov = state.hover_pos.is_some_and(|p| contains(src_r, p));
    fill_rounded(
        ctx,
        src_r,
        12.0,
        d2d_color(
            if tr.editing || src_hov {
                palette.hover
            } else {
                palette.card
            },
            0.92 * alpha,
        ),
    );
    if tr.editing {
        stroke_rounded(ctx, src_r, 12.0, d2d_color(palette.text, 0.26 * alpha), 1.0);
    }
    fill_rounded(ctx, dst_r, 12.0, d2d_color(palette.card, alpha));

    // Source card header + inline submit button
    let src_meta = if tr.editing {
        "原文 · 直接输入（Enter 翻译 · Ctrl+V 粘贴 · Esc 退出）".to_owned()
    } else {
        match &tr.detected_lang {
            Some(lang) if !tr.source_text.is_empty() => format!("原文 · 识别为 {lang}"),
            _ => format!("原文 · {}", tr.source_lang_label),
        }
    };
    draw_text_aligned(
        ctx,
        &formats.label_sm,
        &src_meta,
        RectF {
            x: src_r.x + 14.0,
            y: src_r.y + 8.0,
            w: src_r.w
                - if zones.translate_submit_btn.is_some() {
                    86.0
                } else {
                    28.0
                },
            h: 16.0,
        },
        if tr.editing { text2 } else { text3 },
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    if let Some(sub_btn) = zones.translate_submit_btn {
        let sub_hov = state.hover_pos.is_some_and(|p| contains(sub_btn, p));
        fill_rounded(
            ctx,
            sub_btn,
            11.0,
            d2d_color(palette.hover, (if sub_hov { 1.0 } else { 0.72 }) * alpha),
        );
        stroke_rounded(
            ctx,
            sub_btn,
            11.0,
            d2d_color(palette.text, (if sub_hov { 0.24 } else { 0.14 }) * alpha),
            1.0,
        );
        draw_text_aligned(
            ctx,
            &formats.label_sm,
            "翻译",
            sub_btn,
            if sub_hov { text1 } else { text2 },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let src_clip = RectF {
        x: src_r.x + 14.0,
        y: src_r.y + 30.0,
        w: src_r.w - 28.0,
        h: (src_r.h - 38.0).max(20.0),
    };
    if tr.editing {
        let display = if tr.source_text.is_empty() && tr.ime_preedit.is_empty() {
            "▏".to_owned()
        } else if tr.ime_preedit.is_empty() {
            format!("{}▏", tr.source_text)
        } else {
            format!("{}{}▏", tr.source_text, tr.ime_preedit)
        };
        draw_text_top_clipped(
            ctx,
            &formats.body_medium,
            &display,
            src_clip,
            0.0,
            if tr.select_all {
                d2d_color(palette.on, alpha)
            } else {
                text1
            },
        );
    } else {
        let src_display = if tr.source_text.is_empty() {
            "点击此处直接打字翻译，或点击右上角「翻译剪贴板」"
        } else {
            tr.source_text.as_str()
        };
        draw_text_top_clipped(
            ctx,
            &formats.body_medium,
            src_display,
            src_clip,
            0.0,
            if tr.source_text.is_empty() {
                text3
            } else {
                text2
            },
        );
    }

    // Result card header: effective target + actual engine used
    let dst_meta = {
        let tgt = tr
            .effective_target
            .as_deref()
            .unwrap_or(&tr.target_lang_label);
        match &tr.engine_used {
            Some(eng) if !tr.result_text.is_empty() => format!("译文 · {tgt} · {eng}"),
            _ => format!("译文 · {tgt}"),
        }
    };
    draw_text_aligned(
        ctx,
        &formats.label_sm,
        &dst_meta,
        RectF {
            x: dst_r.x + 14.0,
            y: dst_r.y + 10.0,
            w: dst_r.w - 110.0,
            h: 16.0,
        },
        text3,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Glass copy button inside result card
    if let Some(button) = zones.translate_copy_btn {
        let copy_hov = state.hover_pos.is_some_and(|p| contains(button, p));
        let ok_green = Rgba::rgb(0x34D399);
        fill_rounded(
            ctx,
            button,
            12.0,
            d2d_color(
                if tr.copied { ok_green } else { palette.hover },
                if tr.copied {
                    0.16 * alpha
                } else if copy_hov {
                    1.0 * alpha
                } else {
                    0.72 * alpha
                },
            ),
        );
        stroke_rounded(
            ctx,
            button,
            12.0,
            if tr.copied {
                d2d_color(ok_green, 0.42 * alpha)
            } else {
                d2d_color(palette.text, (if copy_hov { 0.24 } else { 0.14 }) * alpha)
            },
            1.0,
        );
        draw_text_aligned(
            ctx,
            &formats.label_sm,
            if tr.copied {
                "✓ 已复制"
            } else {
                "复制译文"
            },
            button,
            if tr.copied {
                d2d_color(ok_green, alpha)
            } else if copy_hov {
                text1
            } else {
                text2
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    // Result text (strictly clipped inside dst_r body) + optional phonetic & dictionary entries
    let has_dict = !tr.dict_lines.is_empty();
    let body_top = dst_r.y + 34.0;
    let main_h = result_main_height(dst_r, tr);
    let scroll_y = tr
        .result_scroll
        .clamp(0.0, zones.translate_result_max_scroll);

    let dst_display = if tr.result_text.is_empty() {
        "译文将显示在这里（支持 130+ 语种与单词释义）"
    } else {
        tr.result_text.as_str()
    };
    draw_text_top_clipped(
        ctx,
        &formats.body_medium,
        dst_display,
        RectF {
            x: dst_r.x + 14.0,
            y: body_top,
            w: dst_r.w - 28.0,
            h: main_h,
        },
        scroll_y,
        if tr.result_text.is_empty() {
            text3
        } else {
            text1
        },
    );

    let mut cur_y = body_top + main_h;
    if let Some(phonetic) = tr.phonetic.as_deref().filter(|p| !p.is_empty()) {
        draw_text_aligned(
            ctx,
            &formats.label_sm,
            &format!("/{phonetic}/"),
            RectF {
                x: dst_r.x + 14.0,
                y: cur_y,
                w: dst_r.w - 28.0,
                h: 16.0,
            },
            d2d_color(palette.on, 0.90 * alpha),
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        cur_y += 18.0;
    }

    if has_dict {
        fill_rounded(
            ctx,
            RectF {
                x: dst_r.x + 14.0,
                y: cur_y + 2.0,
                w: dst_r.w - 28.0,
                h: 1.0,
            },
            0.5,
            d2d_color(palette.text, 0.10 * alpha),
        );
        cur_y += 7.0;
        for line in tr.dict_lines.iter().take(3) {
            draw_text_aligned(
                ctx,
                &formats.body_sub,
                line,
                RectF {
                    x: dst_r.x + 14.0,
                    y: cur_y,
                    w: dst_r.w - 28.0,
                    h: 17.0,
                },
                text2,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            cur_y += 18.0;
        }
    }
}
