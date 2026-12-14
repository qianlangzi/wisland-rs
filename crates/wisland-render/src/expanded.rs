use windows::Foundation::Numerics::Matrix3x2;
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

use crate::home_images::HomeImages;
use crate::home_view::{HomeLayout, HomeView, paint_home_page};
use crate::brand::BrandIcons;
use crate::compact::{TextFormats, d2d_color};
use crate::pages_m4::{
    ControlAction, ControlsLayout, M4PagesData, StocksAction, StocksLayout, paint_controls_page,
    paint_messages_page, paint_stocks_page,
};
use crate::weather_view::{WeatherAction, WeatherHeader, paint_weather_page, weather_header};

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
    pub nav_from: PageKey,
    pub nav_progress: f32,
    pub nav_velocity: f32,
    pub nav_origin: Option<NavOrigin>,
    pub drag_tab: Option<PageKey>,
    pub drag_tab_x: f32,
    pub drag_tab_lift: f32,
    pub visible_tabs: Vec<PageKey>,
    pub hover_tab: Option<PageKey>,
    pub hover_pos: Option<PointF>,
    pub pointer_down: bool,
    pub msg_badge_count: usize,
    pub knowledge_filter: String,
    pub knowledge_query: String,
    pub knowledge_cards: Vec<KnowledgeCardView>,
    pub clipboard_cards: Vec<ClipboardCardView>,
    pub knowledge_offset: usize,
    pub knowledge_total: usize,
    pub clipboard_scroll: f32,
    pub clipboard_hover: Option<ClipboardTarget>,
    pub clipboard_copied_id: Option<String>,
    pub translate: TranslatePageView,
    pub media_summary: String,
    pub volume_pct: u32,
    pub m4: M4PagesData,
    pub home: HomeView,
}

impl Default for ExpandedRenderState {
    fn default() -> Self {
        Self {
            active_tab: PageKey::Home,
            nav_from: PageKey::Home,
            nav_progress: 1.0,
            nav_velocity: 0.0,
            nav_origin: None,
            drag_tab: None,
            drag_tab_x: 0.0,
            drag_tab_lift: 0.0,
            visible_tabs: PageKey::ALL.to_vec(),
            hover_tab: None,
            hover_pos: None,
            pointer_down: false,
            msg_badge_count: 0,
            knowledge_filter: "全部".into(),
            knowledge_query: String::new(),
            knowledge_cards: Vec::new(),
            clipboard_cards: Vec::new(),
            knowledge_offset: 0,
            knowledge_total: 0,
            clipboard_scroll: 0.0,
            clipboard_hover: None,
            clipboard_copied_id: None,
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
            home: HomeView::default(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ExpandedHitZones {
    pub tabs: Vec<(PageKey, RectF)>,
    pub nav_pill: Option<RectF>,
    pub search_btn: Option<RectF>,
    pub settings_btn: Option<RectF>,
    pub home: Option<HomeLayout>,
    pub clipboard_clear_btn: Option<RectF>,
    pub clipboard_viewport: Option<RectF>,
    pub clipboard_max_scroll: f32,
    pub clipboard_cards: Vec<(String, RectF)>,
    pub clipboard_pins: Vec<(String, RectF)>,
    pub clipboard_deletes: Vec<(String, RectF)>,
    pub knowledge_cards: Vec<(String, RectF)>,
    pub knowledge_filters: Vec<(&'static str, RectF)>,
    pub translate_clip_btn: Option<RectF>,
    pub translate_source: Option<RectF>,
    pub translate_copy_btn: Option<RectF>,
    pub media_prev: Option<RectF>,
    pub media_play: Option<RectF>,
    pub media_next: Option<RectF>,
    pub media_timeline: Option<RectF>,
    pub message_buttons: Option<(RectF, RectF)>,
    pub message_tiles: Vec<(String, RectF)>,
    weather_buttons: Option<WeatherHeader>,
    pub stock_subtabs: Vec<(usize, RectF)>,
    pub stock_action_btn: Option<RectF>,
    pub stock_research_report: Option<RectF>,
    pub stocks_layout: Option<StocksLayout>,
    pub controls: Option<ControlsLayout>,
    pub volume_slider: Option<RectF>,
    pub clash_modes: Vec<(&'static str, RectF)>,
}

impl ExpandedHitZones {
    pub fn hit_message_action(&self, point: PointF) -> Option<usize> {
        let (add, clear) = self.message_buttons?;
        [add, clear]
            .into_iter()
            .position(|rect| contains(rect, point))
    }

    pub fn hit_weather(&self, point: PointF) -> Option<WeatherAction> {
        self.weather_buttons.as_ref()?.hit(point)
    }
    pub fn hit_tab(&self, pt: PointF) -> Option<PageKey> {
        self.tabs
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(k, _)| *k)
    }

    pub fn hit_clipboard_card(&self, pt: PointF) -> Option<&str> {
        if let Some(vp) = self.clipboard_viewport
            && !contains(vp, pt)
        {
            return None;
        }
        self.clipboard_cards
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(id, _)| id.as_str())
    }

    pub fn hit_clipboard_target(&self, pt: PointF) -> Option<ClipboardTarget> {
        if self.clipboard_clear_btn.is_some_and(|r| contains(r, pt)) {
            return Some(ClipboardTarget::Clear);
        }
        if let Some(vp) = self.clipboard_viewport
            && !contains(vp, pt)
        {
            return None;
        }
        if let Some((id, _)) = self.clipboard_pins.iter().find(|(_, r)| contains(*r, pt)) {
            return Some(ClipboardTarget::Pin(id.clone()));
        }
        if let Some((id, _)) = self
            .clipboard_deletes
            .iter()
            .find(|(_, r)| contains(*r, pt))
        {
            return Some(ClipboardTarget::Delete(id.clone()));
        }
        self.clipboard_cards
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(id, _)| ClipboardTarget::Copy(id.clone()))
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

    pub fn hit_stocks(&self, pt: PointF) -> Option<StocksAction> {
        self.stocks_layout.as_ref()?.hit(pt)
    }

    pub fn hit_stock_row(&self, pt: PointF) -> Option<&str> {
        self.stocks_layout.as_ref()?.hit_stock_row(pt)
    }

    pub fn hit_control(&self, pt: PointF, data: &M4PagesData) -> Option<ControlAction> {
        self.controls.as_ref()?.hit(pt, data)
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
        [self.settings_btn]
            .into_iter()
            .flatten()
            .any(|r| contains(r, pt))
    }
}

fn contains(r: RectF, pt: PointF) -> bool {
    pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h
}

/// Snapshot of an interrupted transition in body-local coordinates.
#[derive(Clone, Debug)]
pub struct NavOrigin {
    pill: RectF,
    tabs: Vec<(PageKey, RectF)>,
}

impl ExpandedRenderState {
    fn content_slide(&self) -> f32 {
        let index = |tab| self.visible_tabs.iter().position(|key| *key == tab).unwrap_or(0);
        let direction = match index(self.active_tab).cmp(&index(self.nav_from)) {
            std::cmp::Ordering::Greater => 1.,
            std::cmp::Ordering::Less => -1.,
            std::cmp::Ordering::Equal => 0.,
        };
        direction * (1. - self.nav_progress).clamp(-0.12, 1.) * 26.
    }

    /// Map the painted page back to its layout, without translating navigation.
    pub fn layout_point(&self, body: RectF, mut point: PointF) -> PointF {
        if point.y >= body.y + PAD - 2. + NAV_H + 8. {
            point.x -= self.content_slide();
        }
        point
    }

    pub fn retarget_nav(&mut self, previous: PageKey, width: f32) {
        // A second wheel tick can arrive while the pill is still in flight.
        // Keep both label positions and the current stretch across that tick.
        self.nav_origin = if (self.nav_progress - 1.).abs() > 0.001 && self.drag_tab.is_none() {
            let mut zones = ExpandedHitZones::default();
            layout_nav(
                RectF {
                    w: width,
                    ..Default::default()
                },
                self,
                previous,
                &mut zones,
            );
            zones.nav_pill.map(|pill| NavOrigin {
                pill,
                tabs: zones.tabs,
            })
        } else {
            None
        };
        self.nav_from = previous;
    }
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

fn layout_nav(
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
    if state.active_tab == PageKey::Knowledge {
        zones.search_btn = Some(RectF {
            x: settings_r.x - 4.0 - btn_s,
            y: btn_y,
            w: btn_s,
            h: btn_s,
        });
    }

    layout_nav(body, state, state.active_tab, &mut zones);

    let content = RectF {
        x: body.x + PAD,
        y: nav_y + nav_h + 8.0,
        w: (body.w - PAD * 2.0).max(40.0),
        h: (body.h - (PAD - 2.0) - nav_h - 8.0 - PAD).max(40.0),
    };

    match state.active_tab {
        PageKey::Weather => {
            zones.weather_buttons = Some(weather_header(
                content,
                &state.m4.weather_cities,
                state.m4.weather_selected,
            ))
        }
        PageKey::Clipboard => {
            if !state.clipboard_cards.is_empty() {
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
        PageKey::Knowledge => {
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
            zones.message_buttons = Some(crate::pages_m4::message_actions(content));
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
            let home = HomeLayout::new(content);
            if state.home.can_seek {
                zones.media_timeline = Some(home.seek);
            }
            zones.media_prev = state.home.can_prev.then_some(home.previous);
            zones.media_play = state.home.can_play_pause.then_some(home.play);
            zones.media_next = state.home.can_next.then_some(home.next);
            zones.home = Some(home);
        }
        PageKey::Stocks => {
            let layout = StocksLayout::new(content, &state.m4);
            zones.stock_action_btn = layout.action_btn.map(|(rect, _)| rect);
            if state.m4.stock_subtab == 4 {
                zones.stock_research_report = Some(RectF {
                    y: content.y + 80.0,
                    h: (content.h - 80.0).max(0.0),
                    ..content
                });
            }
            for (i, rect) in layout.subtabs.iter().enumerate() {
                zones.stock_subtabs.push((i, *rect));
            }
            zones.stocks_layout = Some(layout);
        }
        PageKey::Controls => {
            let layout = ControlsLayout::new(content);
            zones.volume_slider = Some(layout.vol_slider);
            zones.clash_modes = layout.clash_modes.to_vec();
            zones.controls = Some(layout);
        }
    }

    zones
}

/// Paints the expanded NavBar and active page using Direct2D + DirectWrite.
pub(crate) fn paint_expanded(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    brands: &BrandIcons,
    images: &mut HomeImages,
    body: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    if alpha <= 0.01 || body.w < 200.0 || body.h < 100.0 {
        return;
    }
    let zones = layout_expanded_hit_zones(body, state);
    // Keep only visible previews resident, shared by Clipboard and Knowledge.
    if matches!(state.active_tab, PageKey::Knowledge | PageKey::Clipboard) {
        let paths = visible_images(state, &zones);
        images.set_clipboard_images(ctx, &paths);
    } else if !images.clips.is_empty() {
        images.clips.clear();
    }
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

    // 2. Active page content (horizontal slide + fade driven by nav_spring)
    let content = RectF {
        x: body.x + PAD,
        y: body.y + PAD - 2.0 + NAV_H + 8.0,
        w: (body.w - PAD * 2.0).max(40.0),
        h: (body.h - (PAD - 2.0) - NAV_H - 8.0 - PAD).max(40.0),
    };

    let progress = state.nav_progress.clamp(0.0, 1.0);
    let slide_dx = state.content_slide();
    let clip = D2D_RECT_F {
        left: content.x,
        top: content.y,
        right: content.x + content.w,
        bottom: content.y + content.h,
    };
    let alpha = alpha * (0.35 + 0.65 * progress);
    unsafe {
        ctx.PushAxisAlignedClip(
            &clip,
            windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
        if slide_dx != 0. {
            ctx.SetTransform(&Matrix3x2::translation(slide_dx, 0.0));
        }
    }
    match state.active_tab {
        PageKey::Knowledge => {
            paint_knowledge_page(ctx, formats, images, content, &zones, palette, state, alpha)
        }
        PageKey::Clipboard => {
            paint_clipboard_page(ctx, formats, images, content, &zones, palette, state, alpha)
        }
        PageKey::Translate => {
            paint_translate_page(ctx, formats, content, &zones, palette, state, alpha)
        }
        PageKey::Home => {
            paint_home_page(ctx, formats, images, HomeLayout::new(content), palette, &state.home, alpha)
        }
        PageKey::Messages => {
            paint_messages_page(ctx, formats, brands, content, palette, state, alpha)
        }
        PageKey::Stocks => paint_stocks_page(ctx, formats, content, palette, state, alpha),
        PageKey::Weather => paint_weather_page(ctx, formats, content, palette, state, alpha),
        PageKey::Controls => paint_controls_page(ctx, formats, content, palette, state, alpha),
    }
    unsafe {
        if slide_dx != 0. {
            ctx.SetTransform(&Matrix3x2::identity());
        }
        ctx.PopAxisAlignedClip();
    }
}

fn visible_images(state: &ExpandedRenderState, zones: &ExpandedHitZones) -> Vec<String> {
    if state.active_tab == PageKey::Knowledge {
        state
            .knowledge_cards
            .iter()
            .take(zones.knowledge_cards.len())
            .filter_map(|card| card.image_path.clone())
            .collect()
    } else {
        state.clipboard_cards.iter().filter(|card| card.is_image &&
            zones.clipboard_cards.iter().any(|(id,_)| id == &card.id))
            .map(|card| card.image_path.clone()).collect()
    }
}

#[cfg(test)]
mod motion_and_preview_tests {
    use super::*;

    #[test]
    fn page_clicks_follow_the_slide_but_tabs_stay_in_window_coordinates() {
        let body = RectF { x: 80., y: 12., w: 640., h: 380. };
        let mut state = ExpandedRenderState {
            active_tab: PageKey::Translate,
            nav_from: PageKey::Home,
            nav_progress: 0.25,
            ..Default::default()
        };
        for progress in [0., 0.25, 0.8, 1.05, 1.] {
            state.nav_progress = progress;
            let zones = layout_expanded_hit_zones(body, &state);
            let button = zones.translate_source.unwrap();
            let mut painted = button.center();
            painted.x += state.content_slide();
            assert_eq!(state.layout_point(body, painted), button.center());
            let tab = zones.tabs[0].1.center();
            assert_eq!(state.layout_point(body, tab), tab);
        }
    }

    #[test]
    fn interrupted_wheel_motion_continues_from_the_visible_pill() {
        let body = RectF {
            x: 116.,
            y: 12.,
            w: 640.,
            h: 420.,
        };
        let mut state = ExpandedRenderState {
            nav_from: PageKey::Home,
            active_tab: PageKey::Weather,
            nav_progress: 0.43,
            nav_velocity: 4.,
            ..Default::default()
        };
        let before = layout_expanded_hit_zones(body, &state);
        state.active_tab = PageKey::Stocks;
        state.retarget_nav(PageKey::Weather, body.w);
        state.nav_progress = 0.;
        state.nav_velocity = 0.;
        let after = layout_expanded_hit_zones(body, &state);
        assert!((after.nav_pill.unwrap().x - before.nav_pill.unwrap().x).abs() < 0.01);
        assert_eq!(before.tabs.len(), after.tabs.len());
        for ((_, pre), (_, post)) in before.tabs.iter().zip(&after.tabs) {
            assert!((pre.x - post.x).abs() < 0.01);
        }
    }

    #[test]
    fn stretch_trails_the_motion_and_settles_exactly() {
        let r = RectF {
            x: 50.,
            y: 20.,
            w: 76.,
            h: 32.,
        };
        let right = elastic_pill(r, 1500.);
        let left = elastic_pill(r, -1500.);
        assert_eq!(elastic_pill(r, 0.), r);
        assert!(right.w > r.w && right.h < r.h);
        assert!(right.center().x < r.center().x && left.center().x > r.center().x);
        assert_eq!(right.center().y, r.center().y);
    }

    #[test]
    fn only_visible_knowledge_thumbnails_are_requested() {
        let mut state = ExpandedRenderState {
            active_tab: PageKey::Knowledge,
            knowledge_offset: 2,
            ..Default::default()
        };
        state.knowledge_cards = (2..8)
            .map(|i| KnowledgeCardView {
                id: i.to_string(),
                image_path: Some(format!("{i}.png")),
                title: String::new(),
                preview: String::new(),
                kind_label: "图片".into(),
                state_label: String::new(),
                state_tone: CardTone::Neutral,
                tags: vec![],
            })
            .collect();
        let zones = layout_expanded_hit_zones(
            RectF {
                x: 0.,
                y: 0.,
                w: 640.,
                h: 466.,
            },
            &state,
        );
        assert_eq!(
            visible_images(&state, &zones),
            ["2.png", "3.png", "4.png", "5.png", "6.png", "7.png"]
        );
    }
}

fn paint_knowledge_page(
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
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    // Filter chips strip
    for &(f, r) in &zones.knowledge_filters {
        let active = state.knowledge_filter == f;
        let hov = !active && state.hover_pos.is_some_and(|p| contains(r, p));
        let bg = if active {
            d2d_color(palette.pill, alpha)
        } else if hov {
            d2d_color(palette.hover, 0.9 * alpha)
        } else {
            d2d_color(palette.card, 0.75 * alpha)
        };
        let fg = if active {
            d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha)
        } else if hov {
            text1
        } else {
            text2
        };
        fill_rounded(ctx, r, 13.0, bg);
        draw_text_aligned(
            ctx,
            if active { &formats.nav_bold } else { &formats.body_sub },
            f,
            r,
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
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

    for (card, (_, r)) in state.knowledge_cards.iter().zip(&zones.knowledge_cards) {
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

fn paint_clipboard_page(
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
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    if state.clipboard_cards.is_empty() {
        draw_text_aligned(
            ctx,
            &formats.body_medium,
            "暂无剪贴板历史，复制文字或图片后将自动出现在此",
            content,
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

    for ((id, r), ((_, pin_r), (_, del_r))) in zones
        .clipboard_cards
        .iter()
        .zip(zones.clipboard_pins.iter().zip(zones.clipboard_deletes.iter()))
    {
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

fn draw_aspect_fit_rounded(
    ctx: &ID2D1DeviceContext,
    bitmap: &windows::Win32::Graphics::Direct2D::ID2D1Bitmap1,
    bounds: RectF,
    radius: f32,
    alpha: f32,
) {
    use std::mem::ManuallyDrop;
    use windows::Foundation::Numerics::Matrix3x2;
    use windows::Win32::Graphics::Direct2D::{
        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_PARAMETERS1,
    };
    use windows::core::Interface;
    unsafe {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: bounds.x,
                top: bounds.y,
                right: bounds.x + bounds.w,
                bottom: bounds.y + bounds.h,
            },
            radiusX: radius,
            radiusY: radius,
        };
        let Ok(mask) = ctx
            .GetFactory()
            .and_then(|f| f.CreateRoundedRectangleGeometry(&rr))
        else {
            return;
        };
        let Ok(mask) = mask.cast() else { return };
        let mut params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: rr.rect,
            geometricMask: ManuallyDrop::new(Some(mask)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2 {
                M11: 1.0,
                M22: 1.0,
                ..Default::default()
            },
            opacity: 1.0,
            ..Default::default()
        };
        let sz = bitmap.GetSize();
        if sz.width <= 0.0 || sz.height <= 0.0 {
            ManuallyDrop::drop(&mut params.geometricMask);
            return;
        }
        let scale = (bounds.w / sz.width).min(bounds.h / sz.height);
        let dw = sz.width * scale;
        let dh = sz.height * scale;
        let dst = D2D_RECT_F {
            left: bounds.x + (bounds.w - dw) * 0.5,
            top: bounds.y + (bounds.h - dh) * 0.5,
            right: bounds.x + (bounds.w + dw) * 0.5,
            bottom: bounds.y + (bounds.h + dh) * 0.5,
        };
        ctx.PushLayer(&params, None);
        ctx.DrawBitmap(
            bitmap,
            Some(&dst),
            alpha,
            D2D1_INTERPOLATION_MODE_LINEAR,
            None,
            None,
        );
        ctx.PopLayer();
        ManuallyDrop::drop(&mut params.geometricMask);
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
