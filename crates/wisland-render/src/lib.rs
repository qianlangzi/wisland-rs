pub mod brand;
pub mod bundled_fonts;
pub mod compact;
pub mod d2d;
pub mod expanded;
pub mod pet_pack;
pub use pet_pack::PetFitMode;
mod home_images;
mod layered;
pub use layered::blur_backdrop_in_place;
mod home_view;
pub mod pages;
pub mod pages_m4;
mod paint;
pub mod popup;
pub mod settings_view;
mod weather_view;

pub use compact::{
    ActivityBanner, CompactDownloadView, CompactMonitorView, CompactRenderState, CompactTimerView,
    CompactViewMode,
};
pub use d2d::{
    GlassFrame, GpuPreference, LiquidGlassRenderer, RenderError, blur_backdrop, probe_adapter_name,
};
pub use expanded::{
    CardTone, ClipboardCardView, ClipboardTarget, ExpandedHitZones, ExpandedRenderState,
    KnowledgeCardView, PageKey, TranslatePageView, layout_expanded_hit_zones,
};
pub use home_images::{DecodedIcon, decode_launcher_icons};
pub use home_view::{HomeLayout, HomeTarget, HomeView, LauncherTileView, PetFace, PetMood};
pub use pages_m4::{
    ControlAction, ControlsLayout, FundWatchView, M4PagesData, MessageHistoryRow, StockRowView,
    StocksAction, StocksLayout, stock_market_key,
};
pub use popup::{PopupItem, PopupPosition, paint_popup_card, popup_slot_rect};
pub use settings_view::{
    SETTINGS_CATEGORIES, SettingRowView, SettingsHitZones, SettingsViewState,
    layout_settings_hit_zones,
};

pub use weather_view::{
    WeatherAction, WeatherCityView, WeatherDayView, WeatherHourView, WeatherPageView,
    temperature as format_temperature,
};

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct2D::{
        D2D1_DEBUG_LEVEL_NONE, D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED,
        D2D1CreateFactory, ID2D1Factory1,
    };
    use wisland_core::shape::{Edge, RectF, anchored_path, drip_path, neck_path};

    use crate::d2d::{GpuPreference, build_d2d_path, probe_adapter_name};
    use crate::{CompactRenderState, CompactViewMode};

    #[test]
    fn settings_scroll_makes_later_rows_clickable_and_keeps_save_separate() {
        let content = RectF {
            x: 0.0,
            y: 0.0,
            w: 980.0,
            h: 690.0,
        };
        let mut view = crate::SettingsViewState {
            rows: (0..18)
                .map(|index| crate::SettingRowView {
                    key: index.to_string(),
                    label: index.to_string(),
                    value: String::new(),
                    toggleable: true,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let initial = crate::layout_settings_hit_zones(content, &view);
        assert_eq!(initial.row_actions.first().unwrap().0, "0");
        assert!(initial.row_actions.iter().all(|(key, _)| key != "17"));
        view.row_offset = view.rows.len() - initial.visible_count();
        let scrolled = crate::layout_settings_hit_zones(content, &view);
        let (_, row) = scrolled.row_actions.last().unwrap();
        assert_eq!(scrolled.hit_row_action(row.center()), Some("17"));
        assert!(scrolled.apply_btn.is_none());
        let close = scrolled.close_btn.unwrap().center();
        assert!(scrolled.hit_close(close));
        assert!(scrolled.hit_row_action(close).is_none());
    }

    #[test]
    fn active_pill_moves_between_the_old_and_new_tab() {
        let body = RectF {
            x: 0.0,
            y: 0.0,
            w: 640.0,
            h: 420.0,
        };
        let mut state = crate::ExpandedRenderState::default();
        let start = crate::layout_expanded_hit_zones(body, &state)
            .nav_pill
            .unwrap();
        state.active_tab = crate::PageKey::Weather;
        let end = crate::layout_expanded_hit_zones(body, &state)
            .nav_pill
            .unwrap();
        state.nav_progress = 0.0;
        assert_eq!(
            crate::layout_expanded_hit_zones(body, &state).nav_pill,
            Some(start)
        );
        state.nav_progress = 0.5;
        let middle = crate::layout_expanded_hit_zones(body, &state)
            .nav_pill
            .unwrap();
        assert!(start.x < middle.x && middle.x < end.x);
    }

    #[test]
    fn builds_d2d_geometries_for_all_four_edges_and_neck() {
        let factory: ID2D1Factory1 = unsafe {
            D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS {
                    debugLevel: D2D1_DEBUG_LEVEL_NONE,
                }),
            )
            .expect("D2D1 factory")
        };
        let rect = RectF {
            x: 370.0,
            y: 0.0,
            w: 160.0,
            h: 36.0,
        };
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let path = anchored_path(rect, edge, 13.0, 18.0);
            assert!(build_d2d_path(&factory, &path, (0.0, 0.0)).is_some());
        }
        let neck = neck_path(Edge::Top, 0.0, 450.0, 160.0, 24.0, 0.4, 1.0, 13.0, 8.0);
        let drip = drip_path(Edge::Top, 0.0, 450.0, 6.0);
        assert!(build_d2d_path(&factory, &neck, (0.0, 0.0)).is_some());
        assert!(build_d2d_path(&factory, &drip, (0.0, 0.0)).is_some());
    }

    #[test]
    fn low_power_dxgi_adapter_selects_integrated_gpu() {
        let name = probe_adapter_name(GpuPreference::LowPower).expect("DXGI adapter");
        println!("LowPower DXGI adapter: {name}");
        assert!(
            !name.to_ascii_lowercase().contains("nvidia"),
            "LowPower should prefer integrated GPU, got: {name}"
        );
    }

    #[test]
    fn compact_size_hints_match_reference_heights() {
        let mut st = CompactRenderState::default();
        assert_eq!(st.size_hint().1, 34.0);
        st.mode = CompactViewMode::Media;
        assert_eq!(st.size_hint().1, 36.0);
        st.mode = CompactViewMode::Volume;
        assert_eq!(st.size_hint(), (260.0, 40.0));
    }

    #[test]
    fn expanded_nav_places_search_on_knowledge_filter_row() {
        use crate::{ExpandedRenderState, PageKey, layout_expanded_hit_zones};
        let body = RectF {
            x: 130.0,
            y: 0.0,
            w: 640.0,
            h: 400.0,
        };
        let state = ExpandedRenderState {
            active_tab: PageKey::Knowledge,
            ..Default::default()
        };
        let zones = layout_expanded_hit_zones(body, &state);
        assert!(zones.search_btn.is_none());
        let search = zones
            .knowledge_search_btn
            .expect("inline search button on knowledge filter row");
        let (label, rect) = zones.knowledge_filters.last().unwrap();
        assert_eq!(*label, "回收站");
        assert!(rect.x + rect.w < search.x);
        assert!((search.y - rect.y).abs() <= 4.0);
        assert!(search.x + search.w <= body.x + body.w);
        assert_eq!(zones.tabs.len(), 8);
        let center = wisland_core::shape::PointF::new(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
        assert_eq!(zones.hit_knowledge_filter(center), Some("回收站"));
    }

    #[test]
    fn popup_lifecycle_and_slot_geometry() {
        use crate::popup::{
            POPUP_CARD_H, POPUP_CARD_W, POPUP_PAD_X, POPUP_PAD_Y, PopupItem, PopupPosition,
            popup_slot_rect,
        };
        let work = RectF {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1040.0,
        };
        let r0 = popup_slot_rect(work, PopupPosition::BottomRight, 1.0, 0);
        let r1 = popup_slot_rect(work, PopupPosition::BottomRight, 1.0, 1);
        assert_eq!(r0.w, POPUP_CARD_W + POPUP_PAD_X * 2.0);
        assert_eq!(r0.h, POPUP_CARD_H + POPUP_PAD_Y * 2.0);
        assert!(
            r1.y < r0.y,
            "second bottom popup should stack above the first"
        );

        let mut item = PopupItem::new("wechat".into(), "微信".into(), "你好".into());
        assert_eq!(item.opacity(), 0.0);
        item.age_s = 0.2;
        assert_eq!(item.opacity(), 1.0);
        assert!(!item.is_expired());
        item.vanish = 0.5;
        assert!(item.opacity() > 0.0 && item.opacity() < 1.0);
        item.vanish = 1.0;
        assert_eq!(item.opacity(), 0.0);
        assert!(item.is_expired());
    }
}
