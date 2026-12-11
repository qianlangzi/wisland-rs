use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use wisland_core::shape::{PointF, RectF};
use wisland_core::state::{NAV_H, PAD};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PageKey {
    #[default]
    Home,
    Messages,
    Stocks,
    Weather,
    Controls,
    Clipboard,
    Translate,
    Knowledge,
}

impl PageKey {
    pub const ALL: [PageKey; 8] = [
        PageKey::Home,
        PageKey::Messages,
        PageKey::Stocks,
        PageKey::Weather,
        PageKey::Controls,
        PageKey::Clipboard,
        PageKey::Translate,
        PageKey::Knowledge,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Messages => "msg",
            Self::Stocks => "stock",
            Self::Weather => "weather",
            Self::Controls => "ctl",
            Self::Clipboard => "clip",
            Self::Translate => "trans",
            Self::Knowledge => "knowledge",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Home => "主页",
            Self::Messages => "消息",
            Self::Stocks => "股票",
            Self::Weather => "天气",
            Self::Controls => "控制",
            Self::Clipboard => "剪贴板",
            Self::Translate => "翻译",
            Self::Knowledge => "知识",
        }
    }

    pub const fn glyph(self) -> char {
        match self {
            Self::Home => Glyphs::HOME,
            Self::Messages => Glyphs::MESSAGE,
            Self::Stocks => Glyphs::STOCK,
            Self::Weather => Glyphs::CLOUD,
            Self::Controls => Glyphs::SLIDERS,
            Self::Clipboard => Glyphs::CLIP,
            Self::Translate => Glyphs::TRANSLATE,
            Self::Knowledge => Glyphs::BOLT,
        }
    }
}

#[derive(Clone, Debug)]
pub struct KnowledgeCardView {
    pub id: String,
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

#[derive(Clone, Debug)]
pub struct ClipboardCardView {
    pub id: String,
    pub preview: String,
    pub is_image: bool,
    pub pinned: bool,
    pub time_label: String,
}

#[derive(Clone, Debug, Default)]
pub struct TranslatePageView {
    pub platform_label: String,
    pub target_lang: String,
    pub source_text: String,
    pub result_text: String,
    pub busy: bool,
}

#[derive(Clone, Debug)]
pub struct ExpandedRenderState {
    pub active_tab: PageKey,
    pub visible_tabs: Vec<PageKey>,
    pub hover_tab: Option<PageKey>,
    pub msg_badge_count: usize,
    pub knowledge_filter: String,
    pub knowledge_query: String,
    pub knowledge_cards: Vec<KnowledgeCardView>,
    pub clipboard_cards: Vec<ClipboardCardView>,
    pub translate: TranslatePageView,
    pub media_summary: String,
    pub volume_pct: u32,
}

impl Default for ExpandedRenderState {
    fn default() -> Self {
        Self {
            active_tab: PageKey::Home,
            visible_tabs: PageKey::ALL.to_vec(),
            hover_tab: None,
            msg_badge_count: 0,
            knowledge_filter: "全部".into(),
            knowledge_query: String::new(),
            knowledge_cards: Vec::new(),
            clipboard_cards: Vec::new(),
            translate: TranslatePageView {
                platform_label: "DeepSeek · deepseek-flash".into(),
                target_lang: "简体中文".into(),
                source_text: String::new(),
                result_text: String::new(),
                busy: false,
            },
            media_summary: "暂无正在播放的媒体".into(),
            volume_pct: 50,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ExpandedHitZones {
    pub tabs: Vec<(PageKey, RectF)>,
    pub search_btn: Option<RectF>,
    pub settings_btn: Option<RectF>,
    pub clipboard_cards: Vec<(String, RectF)>,
    pub knowledge_cards: Vec<(String, RectF)>,
    pub translate_clip_btn: Option<RectF>,
}

impl ExpandedHitZones {
    pub fn hit_tab(&self, pt: PointF) -> Option<PageKey> {
        self.tabs
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(k, _)| *k)
    }

    pub fn hit_clipboard_card(&self, pt: PointF) -> Option<&str> {
        self.clipboard_cards
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(id, _)| id.as_str())
    }

    pub fn hit_translate_clipboard(&self, pt: PointF) -> bool {
        self.translate_clip_btn.is_some_and(|r| contains(r, pt))
    }
}

fn contains(r: RectF, pt: PointF) -> bool {
    pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h
}

/// Computes layout hit zones for the expanded NavBar and active page (pure geometry, testable).
pub fn layout_expanded_hit_zones(body: RectF, state: &ExpandedRenderState) -> ExpandedHitZones {
    let mut zones = ExpandedHitZones::default();
    let nav_y = body.y + PAD - 2.0;
    let nav_h = NAV_H;

    // Right-aligned settings button (+ search button immediately to its left on Knowledge page)
    let btn_s = 28.0;
    let btn_y = nav_y + (nav_h - btn_s) * 0.5;
    let settings_r = RectF {
        x: body.x + body.w - PAD - btn_s,
        y: btn_y,
        w: btn_s,
        h: btn_s,
    };
    zones.settings_btn = Some(settings_r);
    if state.active_tab == PageKey::Knowledge {
        zones.search_btn = Some(RectF {
            x: settings_r.x - 6.0 - btn_s,
            y: btn_y,
            w: btn_s,
            h: btn_s,
        });
    }

    // Tabs row (left-to-right starting at body.x + PAD)
    let mut tx = body.x + PAD;
    let tab_h = 30.0;
    let tab_y = nav_y + (nav_h - tab_h) * 0.5;
    for &key in &state.visible_tabs {
        let w = if key == state.active_tab { 74.0 } else { 34.0 };
        zones.tabs.push((
            key,
            RectF {
                x: tx,
                y: tab_y,
                w,
                h: tab_h,
            },
        ));
        tx += w + 8.0;
    }

    let content = RectF {
        x: body.x + PAD,
        y: nav_y + nav_h + 8.0,
        w: (body.w - PAD * 2.0).max(40.0),
        h: (body.h - (PAD - 2.0) - nav_h - 8.0 - PAD).max(40.0),
    };

    match state.active_tab {
        PageKey::Clipboard => {
            let col_gap = 10.0;
            let row_gap = 10.0;
            let card_w = (content.w - col_gap) * 0.5;
            let card_h = 84.0;
            for (i, item) in state.clipboard_cards.iter().take(6).enumerate() {
                let col = (i % 2) as f32;
                let row = (i / 2) as f32;
                let r = RectF {
                    x: content.x + col * (card_w + col_gap),
                    y: content.y + row * (card_h + row_gap),
                    w: card_w,
                    h: card_h,
                };
                if r.y + r.h <= content.y + content.h + 4.0 {
                    zones.clipboard_cards.push((item.id.clone(), r));
                }
            }
        }
        PageKey::Knowledge => {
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
        PageKey::Translate => {
            zones.translate_clip_btn = Some(RectF {
                x: content.x + content.w - 104.0,
                y: content.y,
                w: 104.0,
                h: 28.0,
            });
        }
        _ => {}
    }

    zones
}

/// Paints the expanded NavBar and active page using Direct2D + DirectWrite.
pub fn paint_expanded(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    body: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    if alpha <= 0.01 || body.w < 200.0 || body.h < 100.0 {
        return;
    }
    let zones = layout_expanded_hit_zones(body, state);
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);
    let pill_fg = d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha);

    // 1. Top NavBar
    for &(key, r) in &zones.tabs {
        let active = key == state.active_tab;
        let hovered = state.hover_tab == Some(key);
        if active {
            fill_rounded(ctx, r, 15.0, d2d_color(palette.pill, alpha));
            draw_text_aligned(
                ctx,
                &formats.icon_sm,
                &key.glyph().to_string(),
                RectF {
                    x: r.x + 8.0,
                    y: r.y,
                    w: 18.0,
                    h: r.h,
                },
                pill_fg,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            draw_text_aligned(
                ctx,
                &formats.body_medium,
                key.label(),
                RectF {
                    x: r.x + 28.0,
                    y: r.y,
                    w: r.w - 34.0,
                    h: r.h,
                },
                pill_fg,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        } else {
            if hovered {
                fill_rounded(ctx, r, 15.0, d2d_color(palette.hover, alpha));
            }
            draw_text_aligned(
                ctx,
                &formats.icon_sm,
                &key.glyph().to_string(),
                r,
                text2,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }

    // Search button (left of Settings on Knowledge page) + Settings gear
    if let Some(sr) = zones.search_btn {
        fill_rounded(ctx, sr, 14.0, d2d_color(palette.card, 0.7 * alpha));
        draw_text_aligned(
            ctx,
            &formats.icon_sm,
            &Glyphs::SEARCH.to_string(),
            sr,
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    if let Some(gr) = zones.settings_btn {
        draw_text_aligned(
            ctx,
            &formats.icon_sm,
            &Glyphs::GEAR.to_string(),
            gr,
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    // 2. Active page content
    let content = RectF {
        x: body.x + PAD,
        y: body.y + PAD - 2.0 + NAV_H + 8.0,
        w: (body.w - PAD * 2.0).max(40.0),
        h: (body.h - (PAD - 2.0) - NAV_H - 8.0 - PAD).max(40.0),
    };

    match state.active_tab {
        PageKey::Knowledge => paint_knowledge_page(ctx, formats, content, &zones, palette, state, alpha),
        PageKey::Clipboard => paint_clipboard_page(ctx, formats, content, &zones, palette, state, alpha),
        PageKey::Translate => paint_translate_page(ctx, formats, content, &zones, palette, state, alpha),
        PageKey::Home => {
            let card = RectF {
                x: content.x,
                y: content.y,
                w: content.w,
                h: 96.0,
            };
            fill_rounded(ctx, card, 14.0, d2d_color(palette.card, alpha));
            draw_text_aligned(
                ctx,
                &formats.time_bold,
                "媒体与快捷中心",
                RectF {
                    x: card.x + 16.0,
                    y: card.y + 12.0,
                    w: card.w - 32.0,
                    h: 24.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            draw_text_aligned(
                ctx,
                &formats.body_medium,
                &state.media_summary,
                RectF {
                    x: card.x + 16.0,
                    y: card.y + 44.0,
                    w: card.w - 32.0,
                    h: 24.0,
                },
                text2,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
        PageKey::Controls => {
            let card = RectF {
                x: content.x,
                y: content.y,
                w: content.w,
                h: 84.0,
            };
            fill_rounded(ctx, card, 14.0, d2d_color(palette.card, alpha));
            let label = format!("系统音量：{}%", state.volume_pct);
            draw_text_aligned(
                ctx,
                &formats.body_medium,
                &label,
                RectF {
                    x: card.x + 16.0,
                    y: card.y + 14.0,
                    w: card.w - 32.0,
                    h: 24.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
        other => {
            let card = RectF {
                x: content.x,
                y: content.y,
                w: content.w,
                h: 96.0,
            };
            fill_rounded(ctx, card, 14.0, d2d_color(palette.card, alpha));
            let title = format!("{}板块（M4 接入实时数据）", other.label());
            draw_text_aligned(
                ctx,
                &formats.body_medium,
                &title,
                RectF {
                    x: card.x + 16.0,
                    y: card.y + 34.0,
                    w: card.w - 32.0,
                    h: 26.0,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }
}

fn paint_knowledge_page(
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

    // Filter chips strip
    let filters = ["全部", "图片", "文档", "文字", "音频", "视频"];
    let mut fx = content.x;
    for f in filters {
        let active = state.knowledge_filter == f;
        let r = RectF {
            x: fx,
            y: content.y,
            w: 50.0,
            h: 26.0,
        };
        let bg = if active {
            d2d_color(palette.pill, alpha)
        } else {
            d2d_color(palette.card, 0.75 * alpha)
        };
        let fg = if active {
            d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha)
        } else {
            text2
        };
        fill_rounded(ctx, r, 13.0, bg);
        draw_text_aligned(ctx, &formats.body_sub, f, r, fg, DWRITE_TEXT_ALIGNMENT_CENTER);
        fx += 56.0;
    }

    if state.knowledge_cards.is_empty() {
        let empty = RectF {
            x: content.x,
            y: content.y + 42.0,
            w: content.w,
            h: (content.h - 46.0).max(80.0),
        };
        fill_rounded(ctx, empty, 14.0, d2d_color(palette.card, 0.7 * alpha));
        draw_text_aligned(
            ctx,
            &formats.body_medium,
            "将文字、截图或文件拖入灵动岛即可收集到知识库",
            empty,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    for (card, (_, r)) in state.knowledge_cards.iter().zip(&zones.knowledge_cards) {
        fill_rounded(ctx, *r, 12.0, d2d_color(palette.card, alpha));
        draw_text_aligned(
            ctx,
            &formats.body_medium,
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

fn paint_clipboard_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    zones: &ExpandedHitZones,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    if state.clipboard_cards.is_empty() {
        fill_rounded(ctx, content, 14.0, d2d_color(palette.card, 0.7 * alpha));
        draw_text_aligned(
            ctx,
            &formats.body_medium,
            "暂无剪贴板历史，复制文字后将自动出现在此（点击卡片即粘贴）",
            content,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    for (card, (_, r)) in state.clipboard_cards.iter().zip(&zones.clipboard_cards) {
        fill_rounded(ctx, *r, 12.0, d2d_color(palette.card, alpha));
        let prefix = if card.pinned { "★ " } else { "" };
        let title = if card.is_image {
            format!("{prefix}[图片] {}", card.preview)
        } else {
            format!("{prefix}{}", card.preview)
        };
        draw_text_aligned(
            ctx,
            &formats.body_medium,
            &title,
            RectF {
                x: r.x + 12.0,
                y: r.y + 12.0,
                w: r.w - 24.0,
                h: 42.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            &card.time_label,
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

fn paint_translate_page(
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
        fill_rounded(ctx, btn, 14.0, d2d_color(palette.on, alpha));
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            if state.translate.busy { "翻译中…" } else { "翻译剪贴板" },
            btn,
            d2d_color(palette.on_fg, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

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
    fill_rounded(ctx, src_r, 12.0, d2d_color(palette.card, 0.85 * alpha));
    fill_rounded(ctx, dst_r, 12.0, d2d_color(palette.card, alpha));

    let src_display = if state.translate.source_text.is_empty() {
        "按 Ctrl+Alt+J 或点击右上角「翻译剪贴板」开始翻译"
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
        if state.translate.source_text.is_empty() { text3 } else { text2 },
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_text_aligned(
        ctx,
        &formats.body_medium,
        dst_display,
        RectF {
            x: dst_r.x + 14.0,
            y: dst_r.y + 10.0,
            w: dst_r.w - 28.0,
            h: dst_r.h - 20.0,
        },
        if state.translate.result_text.is_empty() { text3 } else { text1 },
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
}

fn fill_rounded(ctx: &ID2D1DeviceContext, r: RectF, radius: f32, color: D2D1_COLOR_F) {
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.x,
            top: r.y,
            right: r.x + r.w,
            bottom: r.y + r.h,
        },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(b) = ctx.CreateSolidColorBrush(&color, None) {
            ctx.FillRoundedRectangle(&rr, &b);
        }
    }
}

fn draw_text_aligned(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: RectF,
    color: D2D1_COLOR_F,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) {
    if text.is_empty() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let d2d_r = D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    };
    unsafe {
        let _ = fmt.SetTextAlignment(align);
        if let Ok(b) = ctx.CreateSolidColorBrush(&color, None) {
            ctx.DrawText(
                &wide,
                fmt,
                &d2d_r,
                &b,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}
