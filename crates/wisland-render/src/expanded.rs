use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use wisland_core::shape::{PointF, RectF};
use wisland_core::state::{NAV_H, PAD};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use crate::brand::BrandIcons;
use crate::compact::{TextFormats, d2d_color};
use crate::pages_m4::{
    M4PagesData, paint_controls_page, paint_home_page, paint_messages_page, paint_stocks_page,
    paint_weather_page,
};
use crate::settings_view::{SettingsViewState, paint_settings_view};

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

    /// Preferred page content height matching `wisland/ui/pages/*.py`.
    pub const fn preferred_height(self) -> f32 {
        match self {
            Self::Home => 240.0,
            Self::Messages => 270.0,
            Self::Stocks => 330.0,
            Self::Weather => 318.0,
            Self::Controls => 202.0,
            Self::Clipboard => 400.0,
            Self::Translate => 330.0,
            Self::Knowledge => 400.0,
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
    pub can_copy: bool,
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
    pub knowledge_offset: usize,
    pub clipboard_offset: usize,
    pub translate: TranslatePageView,
    pub media_summary: String,
    pub volume_pct: u32,
    pub m4: M4PagesData,
    pub settings: SettingsViewState,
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
            knowledge_offset: 0,
            clipboard_offset: 0,
            translate: TranslatePageView {
                platform_label: "DeepSeek · deepseek-flash".into(),
                target_lang: "简体中文".into(),
                source_text: String::new(),
                result_text: String::new(),
                busy: false,
                can_copy: false,
            },
            media_summary: "暂无正在播放的媒体".into(),
            volume_pct: 50,
            m4: M4PagesData::default(),
            settings: SettingsViewState::default(),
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
    pub knowledge_filters: Vec<(&'static str, RectF)>,
    pub translate_clip_btn: Option<RectF>,
    pub translate_source: Option<RectF>,
    pub translate_copy_btn: Option<RectF>,
    pub media_prev: Option<RectF>,
    pub media_play: Option<RectF>,
    pub media_next: Option<RectF>,
    pub media_timeline: Option<RectF>,
    pub message_tiles: Vec<(String, RectF)>,
    pub launcher_tiles: Vec<(String, RectF)>,
    pub stock_subtabs: Vec<(usize, RectF)>,
    pub stock_action_btn: Option<RectF>,
    pub stock_research_report: Option<RectF>,
    pub volume_slider: Option<RectF>,
    pub clash_modes: Vec<(&'static str, RectF)>,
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

    pub fn hit_knowledge_card(&self, pt: PointF) -> Option<&str> {
        self.knowledge_cards
            .iter()
            .find(|(_, rect)| contains(*rect, pt))
            .map(|(id, _)| id.as_str())
    }

    pub fn hit_knowledge_filter(&self, pt: PointF) -> Option<&'static str> {
        self.knowledge_filters
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(f, _)| *f)
    }

    pub fn hit_media_timeline(&self, pt: PointF) -> Option<f64> {
        let rect = self.media_timeline?;
        contains(rect, pt).then(|| f64::from(((pt.x - rect.x) / rect.w).clamp(0.0, 1.0)))
    }

    pub fn hit_message(&self, pt: PointF) -> Option<&str> {
        self.message_tiles
            .iter()
            .find(|(_, rect)| contains(*rect, pt))
            .map(|(kind, _)| kind.as_str())
    }

    pub fn hit_launcher(&self, pt: PointF) -> Option<&str> {
        self.launcher_tiles
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(p, _)| p.as_str())
    }

    pub fn hit_stock_subtab(&self, pt: PointF) -> Option<usize> {
        self.stock_subtabs
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(i, _)| *i)
    }

    pub fn hit_stock_action(&self, pt: PointF) -> bool {
        self.stock_action_btn.is_some_and(|rect| contains(rect, pt))
    }

    pub fn hit_stock_research_report(&self, pt: PointF) -> bool {
        self.stock_research_report
            .is_some_and(|rect| contains(rect, pt))
    }

    pub fn hit_volume_ratio(&self, pt: PointF) -> Option<f32> {
        let r = self.volume_slider?;
        if contains(r, pt) && r.w > 1.0 {
            Some(((pt.x - r.x) / r.w).clamp(0.0, 1.0))
        } else {
            None
        }
    }

    pub fn hit_clash_mode(&self, pt: PointF) -> Option<&'static str> {
        self.clash_modes
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(m, _)| *m)
    }

    pub fn hit_media_prev(&self, pt: PointF) -> bool {
        self.media_prev.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_media_play(&self, pt: PointF) -> bool {
        self.media_play.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_media_next(&self, pt: PointF) -> bool {
        self.media_next.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_clipboard(&self, pt: PointF) -> bool {
        self.translate_clip_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_search(&self, pt: PointF) -> bool {
        self.search_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_source(&self, pt: PointF) -> bool {
        self.translate_source.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_copy(&self, pt: PointF) -> bool {
        self.translate_copy_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_settings(&self, pt: PointF) -> bool {
        self.settings_btn.is_some_and(|r| contains(r, pt))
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
    let btn_s = 30.0;
    let btn_y = nav_y + (nav_h - btn_s) * 0.5;
    let settings_r = RectF {
        x: body.x + body.w - PAD - btn_s,
        y: btn_y,
        w: btn_s,
        h: btn_s,
    };
    zones.settings_btn = Some(settings_r);
    let mut right_reserved = btn_s + 6.0;
    if state.active_tab == PageKey::Knowledge {
        zones.search_btn = Some(RectF {
            x: settings_r.x - 4.0 - btn_s,
            y: btn_y,
            w: btn_s,
            h: btn_s,
        });
        right_reserved += btn_s + 4.0;
    }

    // Centered NavBar tabs matching wisland/ui/nav.py (ICON_W=34, GAP=16, only active expands)
    let tab_h = nav_h - 4.0;
    let tab_y = nav_y + 2.0;
    let widths: Vec<f32> = state
        .visible_tabs
        .iter()
        .map(|&k| {
            if k == state.active_tab {
                34.0 + (k.label().chars().count() as f32) * 13.0 + 26.0
            } else {
                34.0
            }
        })
        .collect();
    let n = widths.len();
    let sum_w: f32 = widths.iter().sum();
    let avail_w = (body.w - PAD * 2.0 - right_reserved - 8.0).max(120.0);
    let gap = if n > 1 {
        ((avail_w - sum_w) / (n as f32 - 1.0)).clamp(6.0, 16.0)
    } else {
        0.0
    };
    let total_w = sum_w + gap * (n.saturating_sub(1) as f32);
    let ideal_left = body.x + (body.w - total_w) * 0.5;
    let max_left = body.x + body.w - PAD - right_reserved - total_w;
    let mut tx = ideal_left.min(max_left).max(body.x + PAD + 2.0);
    for (&key, &w) in state.visible_tabs.iter().zip(&widths) {
        zones.tabs.push((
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

    let content = RectF {
        x: body.x + PAD,
        y: nav_y + nav_h + 8.0,
        w: (body.w - PAD * 2.0).max(40.0),
        h: (body.h - (PAD - 2.0) - nav_h - 8.0 - PAD).max(40.0),
    };

    if state.settings.open {
        return zones;
    }

    match state.active_tab {
        PageKey::Clipboard => {
            let col_gap = 10.0;
            let row_gap = 10.0;
            let card_w = (content.w - col_gap) * 0.5;
            let card_h = 84.0;
            for (i, item) in state
                .clipboard_cards
                .iter()
                .skip(state.clipboard_offset)
                .take(6)
                .enumerate()
            {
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
            let filters = ["全部", "图片", "文档", "文字", "音频", "视频"];
            let mut fx = content.x;
            for f in filters {
                zones.knowledge_filters.push((
                    f,
                    RectF {
                        x: fx,
                        y: content.y,
                        w: 50.0,
                        h: 26.0,
                    },
                ));
                fx += 56.0;
            }
            let filter_h = 30.0;
            let col_gap = 10.0;
            let row_gap = 10.0;
            let card_w = (content.w - col_gap) * 0.5;
            let card_h = 92.0;
            let start_y = content.y + filter_h + 8.0;
            for (i, item) in state
                .knowledge_cards
                .iter()
                .skip(state.knowledge_offset)
                .take(6)
                .enumerate()
            {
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
        PageKey::Messages => {
            let count = state.m4.msg_counts.len().clamp(1, 6);
            let gap = 8.0;
            let slot = (content.w - gap * (count as f32 - 1.0)) / count as f32;
            for (index, (kind, _, _)) in state.m4.msg_counts.iter().take(6).enumerate() {
                zones.message_tiles.push((
                    kind.clone(),
                    RectF {
                        x: content.x + index as f32 * (slot + gap),
                        y: content.y,
                        w: slot,
                        h: 84.0,
                    },
                ));
            }
        }
        PageKey::Home => {
            // Left MediaCard (w=200, h=156) matching pages/home.py
            let media_w = 200.0;
            if !state.m4.media_title.is_empty() {
                zones.media_timeline = Some(crate::pages_m4::media_timeline(content, media_w));
            }
            let cx = content.x + media_w * 0.5;
            let ctl_y = content.y + 114.0;
            zones.media_prev = Some(RectF {
                x: cx - 44.0 - 17.0,
                y: ctl_y + 3.0,
                w: 34.0,
                h: 34.0,
            });
            zones.media_play = Some(RectF {
                x: cx - 20.0,
                y: ctl_y,
                w: 40.0,
                h: 40.0,
            });
            zones.media_next = Some(RectF {
                x: cx + 44.0 - 17.0,
                y: ctl_y + 3.0,
                w: 34.0,
                h: 34.0,
            });
            // Bottom LaunchStrip (y = content.y + 166, 44x44 icons, first slot is '+' button)
            let mut lx = content.x + 50.0;
            let ly = content.y + 166.0;
            for tile in state.m4.launcher.iter().take(10) {
                zones.launcher_tiles.push((
                    tile.path.clone(),
                    RectF {
                        x: lx,
                        y: ly,
                        w: 44.0,
                        h: 44.0,
                    },
                ));
                lx += 50.0;
            }
        }
        PageKey::Stocks => {
            zones.stock_action_btn =
                crate::pages_m4::stock_action(content, state.m4.stock_subtab).map(|(rect, _)| rect);
            if state.m4.stock_subtab == 4 {
                zones.stock_research_report = Some(RectF {
                    y: content.y + 80.0,
                    h: (content.h - 80.0).max(0.0),
                    ..content
                });
            }
            let mut sx = content.x;
            for i in 0..5 {
                zones.stock_subtabs.push((
                    i,
                    RectF {
                        x: sx,
                        y: content.y,
                        w: 76.0,
                        h: 26.0,
                    },
                ));
                sx += 84.0;
            }
        }
        PageKey::Controls => {
            // Left column (w = content.w - 280): Volume thick pill slider at top
            let left_w = (content.w - 280.0).max(200.0);
            zones.volume_slider = Some(RectF {
                x: content.x,
                y: content.y,
                w: left_w,
                h: 38.0,
            });
            // Clash Verge Segmented (w=168, h=28) inside Clash card (y = content.y + 88 + 44)
            let seg_x = content.x + 14.0;
            let seg_y = content.y + 88.0 + 48.0;
            let seg_w = 56.0;
            for (i, key) in ["rule", "global", "direct"].iter().enumerate() {
                zones.clash_modes.push((
                    *key,
                    RectF {
                        x: seg_x + i as f32 * seg_w,
                        y: seg_y,
                        w: seg_w,
                        h: 28.0,
                    },
                ));
            }
        }
        _ => {}
    }

    zones
}

/// Paints the expanded NavBar and active page using Direct2D + DirectWrite.
pub fn paint_expanded(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    brands: &BrandIcons,
    body: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    if alpha <= 0.01 || body.w < 200.0 || body.h < 100.0 {
        return;
    }
    let zones = layout_expanded_hit_zones(body, state);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let pill_fg = d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha);

    // 1. Top NavBar matching wisland/ui/nav.py
    for &(key, r) in &zones.tabs {
        let active = key == state.active_tab;
        let hovered = state.hover_tab == Some(key);
        let rad = r.h * 0.5;
        if active {
            fill_rounded(ctx, r, rad, d2d_color(palette.pill, alpha));
            // Subtle rim_top highlight stroke matching nav.py::_paint_pill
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
            unsafe {
                if let Ok(rb) = ctx.CreateSolidColorBrush(&d2d_color(palette.rim1, 0.45 * alpha), None) {
                    ctx.DrawRoundedRectangle(&rim_rr, &rb, 1.0, None);
                }
            }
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
                    w: r.w - 34.0,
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
                r,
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
                if let Ok(b) = ctx.CreateSolidColorBrush(&d2d_color(Rgba::rgb(0xff453a), alpha), None) {
                    ctx.FillEllipse(&dot, &b);
                }
            }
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

    if state.settings.open {
        paint_settings_view(ctx, formats, content, palette, &state.settings, alpha);
        return;
    }

    match state.active_tab {
        PageKey::Knowledge => {
            paint_knowledge_page(ctx, formats, content, &zones, palette, state, alpha)
        }
        PageKey::Clipboard => {
            paint_clipboard_page(ctx, formats, content, &zones, palette, state, alpha)
        }
        PageKey::Translate => {
            paint_translate_page(ctx, formats, content, &zones, palette, state, alpha)
        }
        PageKey::Home => paint_home_page(ctx, formats, content, palette, state, alpha),
        PageKey::Messages => {
            paint_messages_page(ctx, formats, brands, content, palette, state, alpha)
        }
        PageKey::Stocks => paint_stocks_page(ctx, formats, content, palette, state, alpha),
        PageKey::Weather => paint_weather_page(ctx, formats, content, palette, state, alpha),
        PageKey::Controls => paint_controls_page(ctx, formats, content, palette, state, alpha),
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
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            f,
            r,
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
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

    for (card, (_, r)) in state
        .knowledge_cards
        .iter()
        .skip(state.knowledge_offset)
        .zip(&zones.knowledge_cards)
    {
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

    for (card, (_, r)) in state
        .clipboard_cards
        .iter()
        .skip(state.clipboard_offset)
        .zip(&zones.clipboard_cards)
    {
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
    fill_rounded(ctx, src_r, 12.0, d2d_color(palette.card, 0.85 * alpha));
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
