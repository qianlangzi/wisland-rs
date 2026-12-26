mod clipboard;
mod knowledge;
mod nav;
mod onboarding;
mod plugin_view;
mod translate;

use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{DWRITE_MEASURING_MODE_NATURAL, IDWriteTextFormat};
use wisland_core::shape::{PointF, RectF};
use wisland_core::state::{NAV_H, PAD};
use wisland_core::theme::Glyphs;
use wisland_sdk::{PluginTabInfo, PluginView};

use crate::brand::BrandIcons;
use crate::home_images::HomeImages;
use crate::home_view::{HomeLayout, HomeView, paint_home_page};
use crate::pages_m4::{
    ControlAction, ControlsLayout, M4PagesData, StocksAction, StocksLayout, paint_controls_page,
    paint_messages_page, paint_stocks_page,
};
use crate::paint::PaintContext;
use crate::weather_view::{WeatherAction, WeatherHeader, paint_weather_page, weather_header};

pub use clipboard::{ClipboardCardView, ClipboardTarget};
pub use knowledge::{CardTone, KnowledgeCardView};
pub use nav::NavOrigin;
pub(crate) use nav::elastic_pill;
pub use translate::TranslatePageView;

use clipboard::{layout_clipboard, paint_clipboard_page};
use knowledge::{layout_knowledge, paint_knowledge_page};
use nav::{layout_nav, paint_nav_bar};
use plugin_view::{layout_plugin_page, paint_plugin_page};
use translate::{layout_translate, paint_translate_page};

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
    Plugin(&'static str),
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
            Self::Plugin(id) => id,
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
            Self::Plugin(id) => id,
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
            Self::Plugin(_) => Glyphs::BOLT,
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
            Self::Plugin(_) => 260.0,
        }
    }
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
    pub knowledge_filter_anim: f32,
    pub knowledge_filter_velocity: f32,
    pub knowledge_filter_slide: f32,
    pub knowledge_query: String,
    pub search_focus: Option<PageKey>,
    pub clipboard_query: String,
    pub search_select_all: bool,
    pub search_ime_preedit: String,
    pub knowledge_scroll: f32,
    pub knowledge_cards: Vec<KnowledgeCardView>,
    pub knowledge_banner: Option<(String, String)>,
    pub knowledge_is_obsidian: bool,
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
    pub onboarding_step: Option<u8>,
    pub plugin_tabs: Vec<PluginTabInfo>,
    pub plugin_view: Option<PluginView>,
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
            knowledge_filter_anim: 0.0,
            knowledge_filter_velocity: 0.0,
            knowledge_filter_slide: 0.0,
            knowledge_query: String::new(),
            search_focus: None,
            clipboard_query: String::new(),
            search_select_all: false,
            search_ime_preedit: String::new(),
            knowledge_scroll: 0.0,
            knowledge_cards: Vec::new(),
            knowledge_banner: None,
            knowledge_is_obsidian: false,
            clipboard_cards: Vec::new(),
            knowledge_offset: 0,
            knowledge_total: 0,
            clipboard_scroll: 0.0,
            clipboard_hover: None,
            clipboard_copied_id: None,
            translate: TranslatePageView::default(),
            media_summary: "暂无正在播放的媒体".into(),
            volume_pct: 50,
            m4: M4PagesData::default(),
            home: HomeView::default(),
            onboarding_step: None,
            plugin_tabs: Vec::new(),
            plugin_view: None,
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
    pub knowledge_viewport: Option<RectF>,
    pub knowledge_max_scroll: f32,
    pub inline_search_btn: Option<RectF>,
    pub search_clear_btn: Option<RectF>,
    pub knowledge_banner_btn: Option<RectF>,
    pub translate_src_lang_btn: Option<RectF>,
    pub translate_swap_btn: Option<RectF>,
    pub translate_dst_lang_btn: Option<RectF>,
    pub translate_engine_btn: Option<RectF>,
    pub translate_clip_btn: Option<RectF>,
    pub translate_submit_btn: Option<RectF>,
    pub translate_source: Option<RectF>,
    pub translate_result: Option<RectF>,
    pub translate_result_max_scroll: f32,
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
    pub onboarding_skip_btn: Option<RectF>,
    pub onboarding_next_btn: Option<RectF>,
    pub plugin_buttons: Vec<(String, RectF)>,
    pub plugin_sliders: Vec<(String, RectF)>,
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

    pub fn hit_translate_src_lang(&self, pt: PointF) -> bool {
        self.translate_src_lang_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_swap(&self, pt: PointF) -> bool {
        self.translate_swap_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_dst_lang(&self, pt: PointF) -> bool {
        self.translate_dst_lang_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_engine(&self, pt: PointF) -> bool {
        self.translate_engine_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_clipboard(&self, pt: PointF) -> bool {
        self.translate_clip_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_search(&self, pt: PointF) -> bool {
        self.inline_search_btn.is_some_and(|r| contains(r, pt))
            || self.search_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_search_clear(&self, pt: PointF) -> bool {
        self.search_clear_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_submit(&self, pt: PointF) -> bool {
        self.translate_submit_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_source(&self, pt: PointF) -> bool {
        self.translate_source.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_result(&self, pt: PointF) -> bool {
        self.translate_result.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_translate_copy(&self, pt: PointF) -> bool {
        self.translate_copy_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_onboarding_skip(&self, pt: PointF) -> bool {
        self.onboarding_skip_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_onboarding_next(&self, pt: PointF) -> bool {
        self.onboarding_next_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_settings(&self, pt: PointF) -> bool {
        [self.settings_btn]
            .into_iter()
            .flatten()
            .any(|r| contains(r, pt))
    }

    pub fn hit_plugin_button(&self, pt: PointF) -> Option<&str> {
        self.plugin_buttons
            .iter()
            .rev()
            .find(|(_, r)| contains(*r, pt))
            .map(|(id, _)| id.as_str())
    }

    pub fn hit_plugin_slider(&self, pt: PointF) -> Option<(&str, f32)> {
        self.plugin_sliders
            .iter()
            .rev()
            .find(|(_, r)| contains(*r, pt) && r.w > 1.0)
            .map(|(id, r)| (id.as_str(), Self::plugin_slider_ratio(*r, pt.x)))
    }

    /// Returns true if `pt` hits any interactive expanded control other than the Home pet
    /// (which supports both tapping and island dragging). Blank background returns false.
    pub fn hit_interactive(&self, pt: PointF, state: &ExpandedRenderState) -> bool {
        self.hit_tab(pt).is_some()
            || self.hit_settings(pt)
            || self.hit_search(pt)
            || self.hit_search_clear(pt)
            || self.hit_onboarding_skip(pt)
            || self.hit_onboarding_next(pt)
            || self.home.is_some_and(|home| {
                matches!(
                    home.hit(pt, &state.home),
                    Some(target) if target != crate::HomeTarget::Pet
                )
            })
            || self.hit_media_prev(pt)
            || self.hit_media_play(pt)
            || self.hit_media_next(pt)
            || self.hit_media_timeline(pt).is_some()
            || self.hit_weather(pt).is_some()
            || self.hit_clipboard_target(pt).is_some()
            || self.hit_knowledge_filter(pt).is_some()
            || self.hit_knowledge_card(pt).is_some()
            || self.hit_translate_src_lang(pt)
            || self.hit_translate_swap(pt)
            || self.hit_translate_dst_lang(pt)
            || self.hit_translate_engine(pt)
            || self.hit_translate_submit(pt)
            || self.hit_translate_source(pt)
            || self.hit_translate_result(pt)
            || self.hit_translate_clipboard(pt)
            || self.hit_translate_copy(pt)
            || self.hit_message_action(pt).is_some()
            || self.hit_message(pt).is_some()
            || self.hit_stocks(pt).is_some()
            || self.hit_stock_subtab(pt).is_some()
            || self.hit_stock_action(pt)
            || self.hit_stock_research_report(pt)
            || self.hit_stock_row(pt).is_some()
            || self.hit_control(pt, &state.m4).is_some()
            || self.hit_volume_ratio(pt).is_some()
            || self.hit_clash_mode(pt).is_some()
            || self.controls.is_some_and(|ctrl| {
                (contains(ctrl.vol_slider, pt) && ctrl.vol_slider.w > 1.0)
                    || (contains(ctrl.bri_slider, pt)
                        && ctrl.bri_slider.w > 1.0
                        && state.m4.brightness_pct.is_some())
            })
            || self.hit_plugin_button(pt).is_some()
            || self.hit_plugin_slider(pt).is_some()
    }
}

pub(super) fn contains(r: RectF, pt: PointF) -> bool {
    pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h
}

impl ExpandedRenderState {
    pub fn search_query_mut(&mut self) -> &mut String {
        if self.active_tab == PageKey::Clipboard {
            &mut self.clipboard_query
        } else {
            &mut self.knowledge_query
        }
    }

    pub fn end_search_edit(&mut self) {
        self.search_focus = None;
        self.search_select_all = false;
        self.search_ime_preedit.clear();
    }

    pub fn tab_label(&self, key: PageKey) -> &str {
        match key {
            PageKey::Plugin(id) => self
                .plugin_tabs
                .iter()
                .find(|info| info.id == id)
                .map(|info| info.label.as_str())
                .unwrap_or(id),
            other => other.label(),
        }
    }

    pub fn tab_glyph(&self, key: PageKey) -> char {
        match key {
            PageKey::Plugin(id) => self
                .plugin_tabs
                .iter()
                .find(|info| info.id == id)
                .map(|info| info.glyph)
                .unwrap_or(Glyphs::BOLT),
            other => other.glyph(),
        }
    }

    pub fn tab_preferred_height(&self, key: PageKey) -> f32 {
        match key {
            PageKey::Plugin(id) => {
                if self.active_tab == key
                    && let Some(h) = self.plugin_view.as_ref().and_then(|v| v.preferred_height)
                {
                    return h;
                }
                self.plugin_tabs
                    .iter()
                    .find(|info| info.id == id)
                    .map(|info| info.preferred_height)
                    .unwrap_or(260.0)
            }
            other => other.preferred_height(),
        }
    }

    fn content_slide(&self) -> f32 {
        let index = |tab| {
            self.visible_tabs
                .iter()
                .position(|key| *key == tab)
                .unwrap_or(0)
        };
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

    layout_nav(body, state, state.active_tab, &mut zones);

    let content = RectF {
        x: body.x + PAD,
        y: nav_y + nav_h + 8.0,
        w: (body.w - PAD * 2.0).max(40.0),
        h: (body.h - (PAD - 2.0) - nav_h - 8.0 - PAD).max(40.0),
    };

    if state.onboarding_step.is_some() {
        onboarding::layout_onboarding(content, &mut zones);
        return zones;
    }

    match state.active_tab {
        PageKey::Weather => {
            zones.weather_buttons = Some(weather_header(
                content,
                &state.m4.weather_cities,
                state.m4.weather_selected,
            ))
        }
        PageKey::Clipboard => layout_clipboard(content, state, &mut zones),
        PageKey::Knowledge => layout_knowledge(content, state, &mut zones),
        PageKey::Translate => layout_translate(content, state, &mut zones),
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
            if state.m4.stock_tab() == Some(crate::pages::stocks::StockTab::Research) {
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
        PageKey::Plugin(_) => {
            if let Some(view) = &state.plugin_view {
                layout_plugin_page(content, view, &mut zones);
            }
        }
    }

    zones
}

/// Paints the expanded NavBar and active page using Direct2D + DirectWrite.
pub(crate) fn paint_expanded(
    paint: PaintContext<'_>,
    brands: &BrandIcons,
    images: &mut HomeImages,
    body: RectF,
    state: &ExpandedRenderState,
) {
    let PaintContext {
        ctx,
        formats,
        palette,
        alpha,
    } = paint;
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

    paint_nav_bar(ctx, formats, &zones, palette, state, alpha);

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
    let paint = paint.faded(0.35 + 0.65 * progress);
    let alpha = paint.alpha;
    unsafe {
        ctx.PushAxisAlignedClip(
            &clip,
            windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
        if slide_dx != 0. {
            ctx.SetTransform(&Matrix3x2::translation(slide_dx, 0.0));
        }
    }
    if let Some(step) = state.onboarding_step {
        onboarding::paint_onboarding(paint, content, &zones, state, step);
    } else {
        match state.active_tab {
            PageKey::Knowledge => paint_knowledge_page(paint, images, content, &zones, state),
            PageKey::Clipboard => paint_clipboard_page(paint, images, content, &zones, state),
            PageKey::Translate => {
                paint_translate_page(ctx, formats, content, &zones, palette, state, alpha)
            }
            PageKey::Home => paint_home_page(paint, images, HomeLayout::new(content), &state.home),
            PageKey::Messages => {
                paint_messages_page(ctx, formats, brands, content, palette, state, alpha)
            }
            PageKey::Stocks => paint_stocks_page(ctx, formats, content, palette, state, alpha),
            PageKey::Weather => paint_weather_page(ctx, formats, content, palette, state, alpha),
            PageKey::Controls => paint_controls_page(ctx, formats, content, palette, state, alpha),
            PageKey::Plugin(_) => {
                if let Some(view) = &state.plugin_view {
                    paint_plugin_page(ctx, formats, content, palette, state, view, alpha);
                }
            }
        }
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
            .filter(|card| zones.knowledge_cards.iter().any(|(id, _)| id == &card.id))
            .filter_map(|card| card.image_path.clone())
            .collect()
    } else {
        state
            .clipboard_cards
            .iter()
            .filter(|card| {
                card.is_image && zones.clipboard_cards.iter().any(|(id, _)| id == &card.id)
            })
            .map(|card| card.image_path.clone())
            .collect()
    }
}

pub(super) fn draw_aspect_fit_rounded(
    ctx: &ID2D1DeviceContext,
    bitmap: &windows::Win32::Graphics::Direct2D::ID2D1Bitmap1,
    bounds: RectF,
    radius: f32,
    alpha: f32,
) {
    use std::mem::ManuallyDrop;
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

pub(super) fn fill_rounded(ctx: &ID2D1DeviceContext, r: RectF, radius: f32, color: D2D1_COLOR_F) {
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
        if let Some(b) = crate::d2d::solid_brush(ctx, &color) {
            ctx.FillRoundedRectangle(&rr, &b);
        }
    }
}

pub(super) fn draw_text_aligned(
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
        if let Some(b) = crate::d2d::solid_brush(ctx, &color) {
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

#[cfg(test)]
mod motion_and_preview_tests {
    use super::*;

    #[test]
    fn page_clicks_follow_the_slide_but_tabs_stay_in_window_coordinates() {
        let body = RectF {
            x: 80.,
            y: 12.,
            w: 640.,
            h: 380.,
        };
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
            ["2.png", "3.png", "4.png", "5.png"]
        );
        state.knowledge_scroll = zones.knowledge_max_scroll;
        let scrolled = layout_expanded_hit_zones(
            RectF {
                x: 0.,
                y: 0.,
                w: 640.,
                h: 466.,
            },
            &state,
        );
        let scrolled_imgs = visible_images(&state, &scrolled);
        assert!(scrolled_imgs.iter().any(|p| p == "6.png"));
        assert!(scrolled_imgs.iter().any(|p| p == "7.png"));
    }
}
