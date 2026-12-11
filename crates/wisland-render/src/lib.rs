pub mod brand;
pub mod compact;
pub mod d2d;
pub mod expanded;
pub mod pages_m4;
pub mod popup;
pub mod settings_view;

pub use compact::{ActivityBanner, CompactRenderState, CompactViewMode};
pub use d2d::{GlassFrame, GpuPreference, LiquidGlassRenderer, RenderError, probe_adapter_name};
pub use expanded::{
    CardTone, ClipboardCardView, ExpandedHitZones, ExpandedRenderState, KnowledgeCardView, PageKey,
    TranslatePageView, layout_expanded_hit_zones,
};
pub use pages_m4::{
    LauncherTileView, M4PagesData, MessageHistoryRow, StockRowView, WeatherHourView,
    WeatherPageView,
};
pub use popup::{PopupItem, PopupPosition, paint_popup_card, popup_slot_rect};
pub use settings_view::{
    SETTINGS_CATEGORIES, SettingRowView, SettingsHitZones, SettingsViewState,
    layout_settings_hit_zones,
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
    fn expanded_nav_places_search_left_of_settings_on_knowledge_tab() {
        use crate::{ExpandedRenderState, PageKey, layout_expanded_hit_zones};
        let body = RectF {
            x: 130.0,
            y: 0.0,
            w: 640.0,
            h: 400.0,
        };
        let mut state = ExpandedRenderState::default();
        state.active_tab = PageKey::Knowledge;
        let zones = layout_expanded_hit_zones(body, &state);
        let search = zones.search_btn.expect("search button on knowledge tab");
        let settings = zones.settings_btn.expect("settings button");
        assert!(search.x + search.w < settings.x);
        assert_eq!(zones.tabs.len(), 8);
    }
}
