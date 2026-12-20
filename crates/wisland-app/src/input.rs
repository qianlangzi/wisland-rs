use std::time::{Duration, Instant};
use chrono::Local;
use tracing::warn;
use wisland_core::shape::{PointF, RectF};
use wisland_core::state::{IslandGeometry, IslandMode, NAV_H, PAD};
use wisland_core::theme::MotionMode;
use wisland_render::{
    ClipboardTarget, CompactRenderState, CompactViewMode,
    ExpandedRenderState, HomeLayout, HomeTarget, PageKey, StocksAction, WeatherAction,
    layout_expanded_hit_zones, stock_market_key,
};
use wisland_services::fund_workflows::{simulate, valid_code};
use wisland_services::stocks::{StockService, normalize_stock_code};
use wisland_services::translate::{LANGUAGES, TranslateEngine};
use wisland_win32::{
    IslandWindow, MouseButton, NotificationItem, TrayMenuItem, WinEvent, clipboard_sequence,
    exe_name_of_hwnd, is_shell_flash_candidate, launch_app, pick_open_file,
    prompt_text, read_clipboard_files, read_clipboard_image, read_clipboard_text, view_text,
    write_clipboard_text,
};
use crate::config_sync::{
    activation_task, animation_period, body_bounds, extract_string_list, save_tab_order,
    sync_clipboard_views, sync_knowledge_views,
};
use crate::frame_loop::AppState;
use crate::funds;
use crate::home_state;
use crate::input_inline::open_knowledge_in_obsidian;
use crate::knowledge_capture::{self, CaptureRequest, Material};
use crate::weather_ui;
use crate::workers::{
    AsyncMsg, MediaCommand, query_fund, spawn_stocks, spawn_translation, start_research,
};

pub(crate) const HOTKEY_TOGGLE_ID: i32 = 1;
pub(crate) const HOTKEY_CLIPBOARD_ID: i32 = 2;
pub(crate) const HOTKEY_TRANSLATE_ID: i32 = 3;
pub(crate) const HOTKEY_KNOWLEDGE_ID: i32 = 4;

pub(crate) fn page_content_height(expanded: &ExpandedRenderState) -> f32 {
    if expanded.active_tab == PageKey::Clipboard && expanded.clipboard_cards.is_empty() {
        150.0
    } else {
        expanded.tab_preferred_height(expanded.active_tab)
    }
}
pub(crate) const DRAG_SLOP: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlayTarget {
    Compact,
    Expanded,
}

pub(crate) struct PointerPress {
    pub(crate) at: Instant,
    pub(crate) screen: PointF,
    pub(crate) offset: PointF,
    pub(crate) dpi: f32,
    pub(crate) foreground: isize,
    pub(crate) play: Option<(PlayTarget, String, String)>,
    pub(crate) no_drag: bool,
}

impl PointerPress {
    fn compact_play(&self)->bool{
        matches!(&self.play,Some((PlayTarget::Compact,_,_)))
    }
    fn moved(&self, screen: PointF) -> bool {
        (screen.x - self.screen.x).hypot(screen.y - self.screen.y) >= DRAG_SLOP * self.dpi
    }

    pub(crate) fn is_held(&self, button_down: bool, foreground: isize) -> bool {
        button_down && foreground == self.foreground
    }

    pub(crate) fn can_start_drag(&self, screen: PointF, held: bool) -> bool {
        held && self.play.is_none() && !self.no_drag && self.moved(screen)
    }

    fn is_click(&self, screen: PointF, foreground: isize) -> bool {
        foreground == self.foreground && !self.moved(screen)
    }

    fn play_command(
        self,
        release: Option<PlayTarget>,
        app: &str,
        title: &str,
    ) -> Option<(String, String)> {
        let (target, pressed_app, pressed_title) = self.play?;
        (release == Some(target)
            && !pressed_app.is_empty()
            && pressed_app == app
            && pressed_title == title)
            .then_some((pressed_app, pressed_title))
    }
}

#[cfg(test)]
mod pointer_tests {
    use super::*;
    use crate::config_sync::{glint_region, needs_region_update, viewport_size};
    use wisland_core::shape::Edge;
    use wisland_core::state::{MINI_DEPTH, MINI_LENGTH};

    #[test]
    fn captured_seek_ignores_vertical_exit_clamps_and_rejects_track_changes() {
        let track = RectF { x: 20., y: 80., w: 200., h: 24. };
        let mut view = ExpandedRenderState::default();
        view.active_tab = PageKey::Home;
        view.nav_progress = 1.;
        view.home.can_seek = true;
        let pos = |x, y, version| seek_ratio(&view, RectF::default(), track, PointF::new(x,y), 2, version);
        assert_eq!(pos(120., -100., 2), Some(0.5));
        assert_eq!(pos(-10., 300., 2), Some(0.));
        assert_eq!(pos(300., 20., 2), Some(1.));
        assert_eq!(pos(120., 90., 3), None);
        view.home.can_seek = false;
        assert_eq!(seek_ratio(&view, RectF::default(), track, track.center(), 2, 2), None);
    }

    #[test]
    fn wheel_tracks_fractional_input_and_stops_at_stock_boundaries() {
        let mut fraction = 0.;
        assert_eq!(wheel_steps(&mut fraction, -0.5), 0);
        assert_eq!(wheel_index(5, 0, wheel_steps(&mut fraction, -0.5)), Some(1));
        assert_eq!(wheel_index(5, 4, -1), None);
        assert_eq!(wheel_index(5, 0, 1), None);
        assert_eq!(wheel_index(5, 3, 2), Some(1));
        assert_eq!(wheel_index(0, 0, -1), None);
        assert_eq!(wheel_steps(&mut fraction, 0.75), 0);
        assert_eq!(wheel_steps(&mut fraction, -1.), -1);
    }

    #[test]
    fn compact_viewports_fit_media_with_badges_on_each_edge() {
        let state = CompactRenderState {
            mode: CompactViewMode::Media,
            media_playing: true,
            lyric_line: Some("lyrics".into()),
            label_width: 1000.,
            badges: vec!["mail".into(); 6],
            ..Default::default()
        };
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let (width, height) = viewport_size(edge, 1., false);
            let (w, h) = state.size_hint_for_edge(edge);
            assert!(width >= w + 36. && height >= h + 36.);
            for scale in [0.5, 1., 1.5, 2.5] {
                let (w, h) = viewport_size(edge, scale, true);
                let bounds = RectF {
                    x: 0.,
                    y: 0.,
                    w: 3000.,
                    h: 3000.,
                };
                let mut shape =
                    IslandGeometry::new(bounds, edge, 0.5, MINI_LENGTH * scale, MINI_DEPTH * scale);
                shape.set_layout_scale(scale);
                shape.set_expanded(true, 400. * scale);
                for _ in 0..160 {
                    shape.step(1. / 120.);
                    let outer = shape.build_paths().bounds(body_bounds(&shape));
                    assert!(
                        outer.w + 16. <= w && outer.h + 16. <= h,
                        "{edge:?} {scale} {outer:?} in {w}x{h}"
                    );
                }
            }
        }
    }

    fn press(play: Option<PlayTarget>) -> PointerPress {
        PointerPress {
            at: Instant::now(),
            screen: PointF::new(100.0, 200.0),
            offset: PointF::default(),
            dpi: 2.0,
            foreground: 1,
            play: play.map(|target| (target, "app".into(), "song".into())),
            no_drag: false,
        }
    }

    #[test]
    fn a_released_button_or_foreground_change_ends_the_gesture() {
        let press = press(None);
        assert!(press.is_held(true, 1));
        assert!(!press.is_held(false, 1));
        assert!(!press.is_held(true, 2));
        assert!(press.is_click(PointF::new(108.0, 200.0), 1));
        assert!(!press.is_click(PointF::new(116.0, 200.0), 1));
        assert!(!press.is_click(PointF::new(100.0, 200.0), 2));
    }

    #[test]
    fn compact_pet_face_stays_interactive_while_margins_and_badges_expand() {
        let now = Instant::now();
        let mut compact = CompactRenderState {
            mode: CompactViewMode::Pet,
            badges: vec!["chat".into()],
            ..Default::default()
        };
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let (w, h) = compact.size_hint_for_edge(edge);
            let geom = IslandGeometry::new(RectF { x: 0., y: 0., w: 900., h: 680. }, edge, 0.5, w, h);
            let body = body_bounds(&geom);
            let face = compact.pet_center(body, edge);
            let (margin, badge) = if edge.is_horizontal() {
                (
                    PointF::new(body.x + 12.0, body.center().y),
                    PointF::new(body.x + body.w - 16.0, body.center().y),
                )
            } else {
                (
                    PointF::new(body.center().x, body.y + 10.0),
                    PointF::new(body.center().x, body.y + body.h - 14.0),
                )
            };
            let mut since = None;
            update_compact_hover(&mut compact, &geom, margin, &mut since, now);
            assert_eq!(since, Some(now), "{edge:?} margin should expand");
            update_compact_hover(&mut compact, &geom, face, &mut since, now + Duration::from_millis(50));
            assert_eq!(since, None, "{edge:?} pet face should suppress hover expand");
            update_compact_hover(&mut compact, &geom, badge, &mut since, now + Duration::from_millis(80));
            assert!(since.is_some(), "{edge:?} badge area should expand");
        }
        let mini = IslandGeometry::new(RectF { x: 0., y: 0., w: 900., h: 680. }, Edge::Top, 0.5, MINI_LENGTH, MINI_DEPTH);
        assert!(!compact.in_pet_zone(body_bounds(&mini), Edge::Top, body_bounds(&mini).center()));
    }

    #[test]
    fn hovering_padded_control_cancels_pending_expansion_on_each_edge(){
        let now=Instant::now();
        let mut compact=CompactRenderState{mode:CompactViewMode::Media,media_playing:true,can_play_pause:true,media_title:"video".into(),badges:vec!["chat".into()],..Default::default()};
        for edge in [Edge::Top,Edge::Bottom,Edge::Left,Edge::Right]{
            let (w,h)=compact.size_hint_for_edge(edge);
            let geom=IslandGeometry::new(RectF{x:0.,y:0.,w:900.,h:680.},edge,0.5,w,h);
            let body=body_bounds(&geom);
            let mut since=None;
            update_compact_hover(&mut compact,&geom,body.center(),&mut since,now);
            assert_eq!(since,Some(now));
            let mut padded=compact.media_play_rect(body,edge).center();
            if edge.is_horizontal(){padded.x-=19.;}else{padded.y-=19.;}
            assert!(geom.hit_test(padded));
            update_compact_hover(&mut compact,&geom,padded,&mut since,now+Duration::from_millis(150));
            assert_eq!(since,None);
            assert_eq!(play_target(&geom,&ExpandedRenderState::default(),&compact,padded),Some(PlayTarget::Compact));
            compact.can_play_pause = false;
            assert!(!compact.hit_play(body, edge, padded));
            // Hovering the play/pause button zone must never trigger expand even when paused or non-interactive.
            compact.media_playing = false;
            update_compact_hover(&mut compact, &geom, padded, &mut since, now + Duration::from_millis(200));
            assert_eq!(since, None);
            // Hovering or clicking a notification badge next to the play button must not trigger playback.
            let badge_pt = if edge.is_horizontal() {
                PointF::new(body.x + body.w - 16.0, body.center().y)
            } else {
                PointF::new(body.center().x, body.y + body.h - 14.0)
            };
            assert!(!compact.in_play_zone(body, edge, badge_pt));
            assert!(!compact.hit_play(body, edge, badge_pt));
            assert_eq!(
                play_target(&geom, &ExpandedRenderState::default(), &compact, badge_pt),
                None
            );
            compact.media_playing = true;
            compact.can_play_pause = true;
        }
        // Mini 44x10 collapsed pill must never intercept clicks as playback toggle.
        let mini_geom = IslandGeometry::new(
            RectF { x: 0., y: 0., w: 900., h: 680. },
            Edge::Top,
            0.5,
            MINI_LENGTH,
            MINI_DEPTH,
        );
        let mini_body = body_bounds(&mini_geom);
        assert!(!compact.in_play_zone(mini_body, Edge::Top, mini_body.center()));
        assert_eq!(
            play_target(&mini_geom, &ExpandedRenderState::default(), &compact, mini_body.center()),
            None
        );
    }

    #[test]
    fn movement_after_mouse_up_cannot_start_a_drag() {
        let screen = PointF::new(200., 400.);
        let mut p = press(None);
        assert!(p.can_start_drag(screen, true));
        assert!(!p.can_start_drag(screen, false));
        p.no_drag = true;
        assert!(!p.can_start_drag(screen, true));
        assert!(!press(Some(PlayTarget::Expanded)).can_start_drag(screen, true));
    }

    #[test]
    fn interaction_frames_follow_refresh_rate() {
        assert_eq!(animation_period(0), animation_period(60));
        assert_eq!(animation_period(120), animation_period(240));
        assert_eq!(animation_period(165), Duration::from_secs_f64(2. / 165.));
        assert!(animation_period(165) < animation_period(60));
    }

    #[test]
    fn glint_band_tracks_the_exposed_edge() {
        let body = RectF { x: 60., y: 50., w: 220., h: 80. };
        let top = glint_region(body, Edge::Top, false);
        assert!(top.y < 130. && top.y + top.h >= 139. && top.y > 100.);
        let bottom = glint_region(body, Edge::Bottom, false);
        assert!(bottom.y <= 41. && bottom.y + bottom.h > 50.);
        let left = glint_region(body, Edge::Left, false);
        assert!(left.x < 280. && left.x + left.w >= 289.);
        let right = glint_region(body, Edge::Right, false);
        assert!(right.x <= 51. && right.x + right.w > 60.);
    }

    #[test]
    fn clipping_region_waits_for_collapse_but_allows_growth() {
        let old = RectF { x: 0., y: 0., w: 640., h: 466. };
        let small = RectF { h: 240., ..old };
        assert!(!needs_region_update(old, small, true));
        assert!(needs_region_update(small, old, true));
        assert!(needs_region_update(old, small, false));
    }

    #[test]
    fn playback_requires_the_same_button_and_track_at_both_ends() {
        assert!(
            press(None)
                .play_command(Some(PlayTarget::Compact), "app", "song")
                .is_none()
        );
        assert!(
            press(Some(PlayTarget::Compact))
                .play_command(None, "app", "song")
                .is_none()
        );
        assert!(
            press(Some(PlayTarget::Expanded))
                .play_command(Some(PlayTarget::Compact), "app", "song")
                .is_none()
        );
        assert!(
            press(Some(PlayTarget::Compact))
                .play_command(Some(PlayTarget::Compact), "other", "song")
                .is_none()
        );
        assert!(
            press(Some(PlayTarget::Compact))
                .play_command(Some(PlayTarget::Compact), "app", "new song")
                .is_none()
        );
        assert!(
            matches!(press(Some(PlayTarget::Compact)).play_command(Some(PlayTarget::Compact), "app", "song"),
            Some((app, title)) if app == "app" && title == "song")
        );
    }
}

pub(crate) fn update_compact_hover(
    compact: &mut CompactRenderState,
    local: &IslandGeometry,
    point: PointF,
    enter: &mut Option<Instant>,
    now: Instant,
) {
    let body = body_bounds(local);
    if compact.in_play_zone(body, local.edge, point)
        || compact.in_pet_zone(body, local.edge, point)
    {
        *enter = None;
    } else {
        enter.get_or_insert(now);
    }
}

pub(crate) fn play_target(
    local: &IslandGeometry,
    expanded: &ExpandedRenderState,
    compact: &CompactRenderState,
    point: PointF,
) -> Option<PlayTarget> {
    let body = body_bounds(local);
    if local.expanded {
        return layout_expanded_hit_zones(body, expanded)
            .hit_media_play(point)
            .then_some(PlayTarget::Expanded);
    }
    compact.hit_play(body,local.edge,point).then_some(PlayTarget::Compact)
}

fn seek_ratio(
    view: &ExpandedRenderState, body: RectF, track: RectF, pointer: PointF,
    pressed_generation: u64, current_generation: u64,
) -> Option<f64> {
    if pressed_generation != current_generation || !view.home.can_seek
        || view.active_tab != PageKey::Home || track.w <= 0.
    {
        return None;
    }
    // Map x through the page transition even when the cursor has left the page.
    let x = view.layout_point(body, PointF::new(pointer.x, track.center().y)).x;
    Some(f64::from(((x - track.x) / track.w).clamp(0., 1.)))
}

pub(crate) fn cycle_compact_view(current: CompactViewMode, forward: bool) -> CompactViewMode {
    const ORDER: [CompactViewMode; 4] = [
        CompactViewMode::Clock,
        CompactViewMode::Pet,
        CompactViewMode::Media,
        CompactViewMode::Monitor,
    ];
    let idx = ORDER.iter().position(|&m| m == current).unwrap_or(0);
    let next = if forward {
        (idx + 1) % ORDER.len()
    } else {
        (idx + ORDER.len() - 1) % ORDER.len()
    };
    ORDER[next]
}

pub(crate) fn select_market(data: &mut wisland_render::M4PagesData, market: usize) {
    data.stock_market = market;
    data.stock_selected = None;
    data.stock_minute_points.clear();
    data.stock_minute_loading = false;
    data.stock_status.clear();
}

pub(crate) fn on_tab_strip(tabs: &[RectF], point: PointF) -> bool {
    let (Some(first), Some(last)) = (tabs.first(), tabs.last()) else { return false };
    (first.x..=last.x + last.w).contains(&point.x)
        && (first.y..=first.y + first.h).contains(&point.y)
}

pub(crate) fn wheel_steps(remainder: &mut f32, delta: f32) -> isize {
    if remainder.signum() != delta.signum() {
        *remainder = 0.0;
    }
    *remainder += delta;
    let steps = remainder.trunc();
    *remainder -= steps;
    steps as isize
}

pub(crate) fn wheel_index(count: usize, index: usize, steps: isize) -> Option<usize> {
    let next = index
        .saturating_add_signed(steps.saturating_neg())
        .min(count.checked_sub(1)?);
    (next != index).then_some(next)
}

pub(crate) fn wheel_tab(tabs: &[PageKey], current: PageKey, steps: isize) -> Option<PageKey> {
    let index = tabs.iter().position(|tab| *tab == current)?;
    Some(tabs[wheel_index(tabs.len(), index, steps)?])
}

pub(crate) fn compact_view(value: &str, auto_cycle_s: u64) -> CompactViewMode {
    if auto_cycle_s > 0 {
        return CompactViewMode::Pet;
    }
    match value {
        "pet" => CompactViewMode::Pet,
        "media" | "music" => CompactViewMode::Media,
        "monitor" => CompactViewMode::Monitor,
        _ => CompactViewMode::Clock,
    }
}

pub(crate) struct TabDragState {
    pub(crate) key: PageKey,
    pub(crate) press_x: f32,
    pub(crate) offset_x: f32,
    pub(crate) active: bool,
    pub(crate) start_order: Vec<PageKey>,
}


impl AppState<'_> {
    pub(crate) fn refresh_display_timing(&mut self) {
        self.display_hz = self.window.refresh_hz().clamp(24, 1000);
        self.interaction_period = animation_period(self.display_hz);
    }

    pub(crate) fn handle_window_events(&mut self, now: Instant) {
    for ev in self.window.pump_events() {
        match ev {
            WinEvent::Quit => self.running = false,
            WinEvent::Hotkey { id } => match id {
                HOTKEY_TOGGLE_ID => {
                    self.hover_enter_at = None;
                    self.hover_leave_at = None;
                    self.geom.set_expanded(!self.geom.expanded, page_content_height(&self.expanded) * self.scale);
                    self.dirty = true;
                }
                HOTKEY_CLIPBOARD_ID => {
                    self.expanded.active_tab = PageKey::Clipboard;
                    self.geom.set_expanded(true, page_content_height(&self.expanded) * self.scale);
                    self.dirty = true;
                }
                HOTKEY_TRANSLATE_ID => {
                    self.expanded.active_tab = PageKey::Translate;
                    self.geom.set_expanded(true, page_content_height(&self.expanded) * self.scale);
                    if let Some(txt) = read_clipboard_text() {
                        spawn_translation(&self.rt, &self.config, txt, &mut self.expanded, &self.tx);
                    }
                    self.dirty = true;
                }
                HOTKEY_KNOWLEDGE_ID => {
                    let mut materials: Vec<_> = read_clipboard_files()
                        .into_iter()
                        .map(Material::File)
                        .collect();
                    let max_bytes = self.config
                        .get_u64("knowledge.max_upload_mb")
                        .unwrap_or(256)
                        .saturating_mul(1024 * 1024);
                    if materials.is_empty()
                        && let Some((extension, bytes)) = read_clipboard_image(max_bytes)
                    {
                        materials.push(Material::Image(extension, bytes));
                    }
                    if materials.is_empty()
                        && let Some(text) =
                            read_clipboard_text().filter(|text| !text.trim().is_empty())
                    {
                        materials.push(Material::Text(text));
                    }
                    if materials.is_empty() {
                        let _ = self.tx.send(AsyncMsg::Captured(
                            "剪贴板中没有可收集的文字、截图或文件".into(),
                            false,
                        ));
                    } else {
                        self.queue_capture(CaptureRequest::new(materials, &self.config));
                    }
                }
                _ => {}
            },
            WinEvent::TrayCommand { id } => self.handle_tray_command(id),
            WinEvent::FilesDropped(paths) => {
                let materials = paths.into_iter().map(Material::File).collect();
                self.queue_capture(CaptureRequest::new(materials, &self.config));
            }
            WinEvent::TextDropped(text) => {
                self.queue_capture(CaptureRequest::new(vec![Material::Text(text)], &self.config));
            }
            WinEvent::MouseWheel { delta, .. } if !self.geom.expanded && delta != 0.0 => {
                let previous = self.compact.mode;
                let selected = if matches!(
                    previous,
                    CompactViewMode::Clock
                        | CompactViewMode::Pet
                        | CompactViewMode::Media
                        | CompactViewMode::Monitor
                ) {
                    previous
                } else {
                    self.wheel_view.map_or(self.base_view, |(view, _)| view)
                };
                // Browse without changing the saved preference or the rotation base.
                let temporary = cycle_compact_view(selected, delta < 0.0);
                let seconds = if self.auto_cycle_s == 0 { 15 } else { self.auto_cycle_s.min(15) };
                self.wheel_view = Some((temporary, now + Duration::from_secs(seconds)));
                self.rotation_elapsed = Duration::ZERO;
                if self.geom.motion_mode != MotionMode::Quiet {
                    self.compact.switch_from = Some(previous);
                    self.compact.switch_direction = delta.signum();
                    self.compact.switch_progress = 0.0;
                    self.compact_switch_at = Some(now);
                    if self.geom.edge.is_horizontal() {
                        self.geom.w.v += 110.0 * delta.signum();
                    } else {
                        self.geom.h.v += 85.0 * delta.signum();
                    }
                }
                self.dirty = true;
            }
            WinEvent::MouseWheel { delta, logical } if self.geom.expanded => {
                let body = body_bounds(&self.placement.to_client(&self.geom));
                let logical = self.expanded.layout_point(body, logical);
                if self.expanded.active_tab == PageKey::Stocks {
                    let zones = layout_expanded_hit_zones(body, &self.expanded);
                    if let Some(layout) = zones.stocks_layout.as_ref()
                        && on_tab_strip(&layout.subtabs, logical)
                    {
                        self.wheel_remainder = 0.0;
                        self.market_wheel_remainder = 0.0;
                        let steps = wheel_steps(&mut self.stock_wheel_remainder, delta);
                        if let Some(next) =
                            wheel_index(layout.subtabs.len(), self.expanded.m4.stock_subtab, steps)
                        {
                            self.expanded.m4.stock_subtab = next;
                            self.dirty = true;
                        }
                        continue;
                    }
                    if let Some(tabs) = zones
                        .stocks_layout
                        .as_ref()
                        .and_then(|layout| layout.market_tabs.as_ref())
                        && on_tab_strip(tabs, logical)
                    {
                        self.wheel_remainder = 0.0;
                        self.stock_wheel_remainder = 0.0;
                        let steps = wheel_steps(&mut self.market_wheel_remainder, delta);
                        if let Some(next) =
                            wheel_index(tabs.len(), self.expanded.m4.stock_market, steps)
                        {
                            select_market(&mut self.expanded.m4, next);
                            self.dirty = true;
                        }
                        continue;
                    }
                }
                if self.expanded.active_tab == PageKey::Knowledge {
                    let zones = layout_expanded_hit_zones(body, &self.expanded);
                    let rects: Vec<RectF> =
                        zones.knowledge_filters.iter().map(|(_, r)| *r).collect();
                    if on_tab_strip(&rects, logical) {
                        self.wheel_remainder = 0.0;
                        self.market_wheel_remainder = 0.0;
                        let steps = wheel_steps(&mut self.stock_wheel_remainder, delta);
                        let current = zones
                            .knowledge_filters
                            .iter()
                            .position(|(f, _)| *f == self.expanded.knowledge_filter)
                            .unwrap_or(0);
                        if let Some(next) =
                            wheel_index(zones.knowledge_filters.len(), current, steps)
                        {
                            self.expanded.knowledge_filter =
                                zones.knowledge_filters[next].0.to_owned();
                            self.expanded.knowledge_offset = 0;
                            self.expanded.knowledge_scroll = 0.0;
                            if let Some(store) = &self.knowledge_store {
                                sync_knowledge_views(store, &mut self.expanded);
                            }
                            self.dirty = true;
                        }
                        continue;
                    }
                }
                self.stock_wheel_remainder = 0.0;
                self.market_wheel_remainder = 0.0;
                if self.expanded.active_tab == PageKey::Home {
                    let zones = layout_expanded_hit_zones(body, &self.expanded);
                    if let Some(home) = zones.home
                        && HomeLayout::contains(home.launcher_strip, logical)
                    {
                        let max_scroll = home.max_scroll(self.expanded.home.launcher.len());
                        if max_scroll > 0.0 {
                            let next = (self.expanded.home.launcher_scroll - delta * 64.0)
                                .clamp(0.0, max_scroll);
                            if (next - self.expanded.home.launcher_scroll).abs() > 0.1 {
                                self.expanded.home.launcher_scroll = next;
                                self.dirty = true;
                            }
                            continue;
                        }
                    }
                }
                if logical.y >= body.y && logical.y <= body.y + PAD - 2.0 + NAV_H + 8.0 {
                    let steps = wheel_steps(&mut self.wheel_remainder, delta);
                    if let Some(next) =
                        wheel_tab(&self.expanded.visible_tabs, self.expanded.active_tab, steps)
                    {
                        self.expanded.active_tab = next;
                        self.dirty = true;
                    }
                    continue;
                }
                if self.expanded.active_tab == PageKey::Translate {
                    let zones = layout_expanded_hit_zones(body, &self.expanded);
                    if zones.translate_result_max_scroll > 0.0 {
                        let next = (self.expanded.translate.result_scroll - delta * 40.0)
                            .clamp(0.0, zones.translate_result_max_scroll);
                        if (next - self.expanded.translate.result_scroll).abs() > 0.1 {
                            self.expanded.translate.result_scroll = next;
                            self.dirty = true;
                        }
                    }
                    continue;
                }
                if self.expanded.active_tab == PageKey::Clipboard {
                    let zones = layout_expanded_hit_zones(body, &self.expanded);
                    if zones.clipboard_max_scroll > 0.0 {
                        let next = (self.expanded.clipboard_scroll - delta * 64.0)
                            .clamp(0.0, zones.clipboard_max_scroll);
                        if (next - self.expanded.clipboard_scroll).abs() > 0.1 {
                            self.expanded.clipboard_scroll = next;
                            self.dirty = true;
                        }
                    }
                    continue;
                }
                if self.expanded.active_tab == PageKey::Knowledge {
                    let zones = layout_expanded_hit_zones(body, &self.expanded);
                    if zones.knowledge_max_scroll > 0.0 {
                        let next = (self.expanded.knowledge_scroll - delta * 64.0)
                            .clamp(0.0, zones.knowledge_max_scroll);
                        if (next - self.expanded.knowledge_scroll).abs() > 0.1 {
                            self.expanded.knowledge_scroll = next;
                            self.dirty = true;
                        }
                    }
                    continue;
                }
                if let PageKey::Plugin(plugin_id) = self.expanded.active_tab {
                    self.handle_plugin_event(
                        plugin_id,
                        wisland_sdk::PluginEvent::Scroll { delta },
                        now,
                    );
                    continue;
                }
                continue;
            }
            WinEvent::MouseUp {
                button: MouseButton::Right,
                logical,
                ..
            } => {
                let body = body_bounds(&self.placement.to_client(&self.geom));
                let logical = self.expanded.layout_point(body, logical);
                let zones = layout_expanded_hit_zones(body, &self.expanded);
                if self.geom.expanded
                    && let Some(HomeTarget::Launcher(index)) = zones
                        .home
                        .and_then(|home| home.hit(logical, &self.expanded.home))
                {
                    let current_name = self.expanded
                        .home
                        .launcher
                        .iter()
                        .find(|tile| tile.index == index)
                        .map(|tile| tile.name.clone())
                        .unwrap_or_default();
                    let action = self.window.choose_menu(&[
                        TrayMenuItem::Command {
                            id: 1,
                            label: "打开".into(),
                        },
                        TrayMenuItem::Separator,
                        TrayMenuItem::Command {
                            id: 2,
                            label: "重命名…".into(),
                        },
                        TrayMenuItem::Command {
                            id: 3,
                            label: "从启动器移除".into(),
                        },
                    ]);
                    match action {
                        Some(1) => {
                            let _ = home_state::launch_home_item(&self.config, index);
                        }
                        Some(2) => {
                            if let Some(name) =
                                prompt_text(self.window.hwnd(), "重命名应用", &current_name, false)
                                && home_state::rename_launcher_item(&mut self.config, index, &name)
                            {
                                let _ = self.config.save(&self.config_path);
                                self.expanded.home.launcher =
                                    home_state::extract_home_launchers(&self.config);
                                self.launcher_icons_pending = true;
                                self.dirty = true;
                            }
                        }
                        Some(3) => {
                            if home_state::remove_launcher_item(&mut self.config, index) {
                                let _ = self.config.save(&self.config_path);
                                self.expanded.home.launcher =
                                    home_state::extract_home_launchers(&self.config);
                                self.launcher_icons_pending = true;
                                self.dirty = true;
                            }
                        }
                        _ => {}
                    }
                } else if self.geom.expanded
                    && let Some(WeatherAction::City(index)) = zones.hit_weather(logical)
                    && let Some(city) = self.weather_cities.get(index)
                {
                    let result =
                        weather_ui::pick_city(&self.window, &self.config, city).and_then(|candidate| {
                            if candidate != self.config {
                                let pin_changed = candidate.get("weather.pinned_city")
                                    != self.config.get("weather.pinned_city");
                                candidate
                                    .save(&self.config_path)
                                    .map_err(|error| error.to_string())?;
                                self.apply_previous =
                                    Some(std::mem::replace(&mut self.config, candidate));
                                if pin_changed {
                                    self.weather_pending_selection =
                                        Some(weather_ui::primary(&self.config));
                                }
                            }
                            Ok(())
                        });
                    if let Err(error) = result {
                        self.expanded.m4.weather_status = error;
                        self.weather_status_until = Some(now + Duration::from_secs(4));
                    }
                    self.dirty = true;
                } else if self.geom.expanded
                    && let Some(id) = zones.hit_clipboard_card(logical)
                    && let Some(store) = &mut self.clip_store
                    && let Some(item) = store.items().iter().find(|item| item.id == id)
                {
                    let pin = if item.pinned {
                        "取消置顶"
                    } else {
                        "置顶"
                    };
                    let action = self.window.choose_menu(&[
                        TrayMenuItem::Command {
                            id: 1,
                            label: pin.into(),
                        },
                        TrayMenuItem::Command {
                            id: 2,
                            label: "删除条目".into(),
                        },
                    ]);
                    match action {
                        Some(1) => store.toggle_pin(id),
                        Some(2) => store.remove(id),
                        _ => continue,
                    }
                    if let Err(error) = store.save(&self.clip_path) {
                        warn!(%error, "could not save clipboard history");
                    }
                    sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
                    self.dirty = true;
                } else if self.geom.expanded
                    && let Some(id) = zones.hit_knowledge_card(logical)
                    && let Some(store) = &mut self.knowledge_store
                    && let Ok(Some(task)) = store.get(id)
                {
                    if let Err(error) =
                        knowledge_capture::card_menu(&self.window, store, &task, &self.config)
                    {
                        let _ = self.tx.send(AsyncMsg::Captured(error, false));
                    }
                    sync_knowledge_views(store, &mut self.expanded);
                    self.dirty = true;
                } else {
                    self.window.show_context_menu();
                }
            }
            WinEvent::MouseDown {
                button: MouseButton::Left,
                screen,
                logical,
            } => {
                let local = self.placement.to_client(&self.geom);
                if self.geom.mode != IslandMode::Dragging && local.hit_test(logical) {
                    let logical = if self.geom.expanded {
                        let point = self.expanded.layout_point(body_bounds(&local), logical);
                        self.expanded.pointer_down = true;
                        self.expanded.hover_pos = Some(point);
                        self.dirty = true;
                        point
                    } else {
                        logical
                    };
                    let mut nav_hit = false;
                    let mut in_content = false;
                    if self.geom.expanded {
                        let body = body_bounds(&local);
                        in_content = logical.y >= body.y + PAD - 2.0 + NAV_H + 8.0;
                        let zones = layout_expanded_hit_zones(body, &self.expanded);
                        if let Some(tab) = zones.hit_tab(logical) {
                            nav_hit = true;
                            if let Some((_, tab_r)) =
                                zones.tabs.iter().find(|(k, _)| *k == tab)
                            {
                                self.expanded.active_tab = tab;
                                self.tab_drag = Some(TabDragState {
                                    key: tab,
                                    press_x: screen.x,
                                    offset_x: logical.x - tab_r.x,
                                    active: false,
                                    start_order: self.expanded.visible_tabs.clone(),
                                });
                                self.dirty = true;
                            }
                        } else if zones.hit_onboarding_skip(logical) {
                            self.expanded.onboarding_step = None;
                            self.config
                                .set("island.onboarding_done", serde_json::json!(true));
                            let _ = self.config.save(&self.config_path);
                            self.dirty = true;
                        } else if zones.hit_onboarding_next(logical) {
                            if let Some(step) = self.expanded.onboarding_step {
                                if step + 1 < 3 {
                                    self.expanded.onboarding_step = Some(step + 1);
                                } else {
                                    self.expanded.onboarding_step = None;
                                    self.config
                                        .set("island.onboarding_done", serde_json::json!(true));
                                    let _ = self.config.save(&self.config_path);
                                }
                                self.dirty = true;
                            }
                        } else if zones.hit_settings(logical) {
                            nav_hit = true;
                        } else if let Some(track) = zones.media_timeline
                            && let Some(ratio) = zones.hit_media_timeline(logical)
                        {
                            self.active_slider = Some(crate::frame_loop::ActiveSlider::MediaSeek {
                                track, generation: self.lyric_generation,
                            });
                            self.expanded.home.seek_preview = Some(ratio);
                            self.window.set_mouse_capture();
                            in_content = true;
                        } else if let PageKey::Plugin(plugin_id) = self.expanded.active_tab
                            && let Some((slider_id, ratio)) = zones.hit_plugin_slider(logical)
                            && let Some((_, track)) = zones
                                .plugin_sliders
                                .iter()
                                .rev()
                                .find(|(id, _)| id == slider_id)
                        {
                            let slider_id = slider_id.to_owned();
                            self.active_slider = Some(crate::frame_loop::ActiveSlider::Plugin {
                                plugin_id,
                                slider_id: slider_id.clone(),
                                track: *track,
                            });
                            self.window.set_mouse_capture();
                            self.handle_plugin_event(
                                plugin_id,
                                wisland_sdk::PluginEvent::SliderChange {
                                    id: slider_id,
                                    value: ratio,
                                },
                                now,
                            );
                        } else if self.expanded.active_tab == PageKey::Controls
                            && let Some(ctrl) = zones.controls
                        {
                            let in_rect = |r: RectF| {
                                logical.x >= r.x
                                    && logical.x <= r.x + r.w
                                    && logical.y >= r.y
                                    && logical.y <= r.y + r.h
                            };
                            if in_rect(ctrl.vol_slider) && !in_rect(ctrl.vol_icon) && ctrl.vol_slider.w > 1.0 {
                                let ratio = wisland_render::ControlsLayout::slider_ratio(
                                    ctrl.vol_slider,
                                    logical.x,
                                );
                                self.active_slider =
                                    Some(crate::frame_loop::ActiveSlider::Volume(ctrl.vol_slider));
                                self.window.set_mouse_capture();
                                self.handle_control_action(wisland_render::ControlAction::Volume(ratio));
                            } else if in_rect(ctrl.bri_slider)
                                && ctrl.bri_slider.w > 1.0
                                && self.expanded.m4.brightness_pct.is_some()
                            {
                                let ratio = wisland_render::ControlsLayout::slider_ratio(
                                    ctrl.bri_slider,
                                    logical.x,
                                );
                                self.active_slider =
                                    Some(crate::frame_loop::ActiveSlider::Brightness(ctrl.bri_slider));
                                self.window.set_mouse_capture();
                                self.handle_control_action(wisland_render::ControlAction::Brightness(ratio));
                            }
                        }
                    }
                    self.pointer_press = Some(PointerPress {
                        at: now,
                        screen,
                        offset: PointF::new(
                            self.geom.cx.x - screen.x / self.placement.dpi,
                            self.geom.cy.x - screen.y / self.placement.dpi,
                        ),
                        dpi: self.placement.dpi,
                        foreground: IslandWindow::foreground_window(),
                        play: if self.minimized_for_maximize
                            && !self.show_normal_compact
                            && !self.geom.expanded
                        {
                            None
                        } else {
                            play_target(&local, &self.expanded, &self.compact, logical).map(|target| {
                                (target, self.media_app_id.clone(), self.compact.media_title.clone())
                            })
                        },
                        no_drag: nav_hit || in_content,
                    });
                    // The contour can retract from under a stationary press.
                    // Keep receiving the release until this gesture ends.
                    if !self.geom.expanded {
                        self.window.set_mouse_capture();
                    }
                    if self.pointer_press.as_ref().is_some_and(PointerPress::compact_play) {
                        self.compact.play_pressed=true;
                        self.dirty=true;
                    }
                    let compact_pet = !self.geom.expanded
                        && !(self.minimized_for_maximize && !self.show_normal_compact)
                        && self.compact.in_pet_zone(body_bounds(&local), local.edge, logical);
                    if compact_pet != self.compact.pet_pressed {
                        self.compact.pet_pressed = compact_pet;
                        self.dirty = true;
                    }
                    self.hover_enter_at = None;
                    self.hover_leave_at = None;
                    if self.geom.expanded && self.expanded.active_tab == PageKey::Home {
                        let zones = layout_expanded_hit_zones(body_bounds(&local), &self.expanded);
                        let pressed = zones
                            .home
                            .and_then(|home| home.hit(logical, &self.expanded.home));
                        if pressed != self.expanded.home.pressed {
                            self.expanded.home.pressed = pressed;
                            self.dirty = true;
                        }
                    }
                }
            }
            WinEvent::MouseMove {
                logical, screen, left_down,
            } => {
                self.hover_leave_at = None;
                if self.active_slider.is_some() {
                    if !left_down {
                        self.active_slider = None;
                        self.dirty |= self.expanded.home.seek_preview.take().is_some();
                        self.expanded.home.pressed = None;
                        self.expanded.pointer_down = false;
                        self.pointer_press = None;
                        self.window.release_mouse_capture();
                        if self.geom.expanded
                            && self.isl_cfg.expand_mode == "hover"
                            && !self.expanded.translate.editing
                            && !self.expanded.knowledge_search_open
                            && !self.placement.to_client(&self.geom).hit_test(logical)
                        {
                            self.hover_leave_at = Some(now);
                        }
                    } else if let Some(slider) = self.active_slider.as_ref() {
                        match slider {
                            crate::frame_loop::ActiveSlider::MediaSeek { track, generation } => {
                                let body = body_bounds(&self.placement.to_client(&self.geom));
                                self.expanded.home.seek_preview = seek_ratio(
                                    &self.expanded, body, *track, logical, *generation, self.lyric_generation,
                                );
                                self.dirty = true;
                            }
                            crate::frame_loop::ActiveSlider::Volume(track) if track.w > 1.0 => {
                                let ratio = wisland_render::ControlsLayout::slider_ratio(*track, logical.x);
                                self.handle_control_action(wisland_render::ControlAction::Volume(ratio));
                            }
                            crate::frame_loop::ActiveSlider::Brightness(track) if track.w > 1.0 => {
                                let ratio = wisland_render::ControlsLayout::slider_ratio(*track, logical.x);
                                self.handle_control_action(wisland_render::ControlAction::Brightness(ratio));
                            }
                            crate::frame_loop::ActiveSlider::Plugin {
                                plugin_id,
                                slider_id,
                                track,
                            } if track.w > 1.0 => {
                                let pid = *plugin_id;
                                let sid = slider_id.clone();
                                let ratio = ((logical.x - track.x) / track.w).clamp(0.0, 1.0);
                                self.handle_plugin_event(
                                    pid,
                                    wisland_sdk::PluginEvent::SliderChange {
                                        id: sid,
                                        value: ratio,
                                    },
                                    now,
                                );
                            }
                            _ => {}
                        }
                        continue;
                    }
                }
                if let Some(drag) = self.tab_drag.as_mut() {
                    if !left_down {
                        if drag.active {
                            self.window.release_mouse_capture();
                            self.expanded.drag_tab = None;
                            self.expanded.drag_tab_lift = 0.0;
                            if self.expanded.visible_tabs != drag.start_order {
                                save_tab_order(&mut self.config, &self.config_path, &self.expanded.visible_tabs);
                            }
                            self.dirty = true;
                        }
                        self.tab_drag = None;
                    } else if self.geom.expanded && self.expanded.visible_tabs.len() > 1 {
                        if !drag.active && (screen.x - drag.press_x).abs() >= DRAG_SLOP * self.placement.dpi {
                            drag.active = true;
                            self.window.set_mouse_capture();
                        }
                        if drag.active {
                            let zones = layout_expanded_hit_zones(
                                body_bounds(&self.placement.to_client(&self.geom)),
                                &self.expanded,
                            );
                            if let Some(idx) =
                                self.expanded.visible_tabs.iter().position(|&k| k == drag.key)
                                && let Some((_, cur_r)) = zones.tabs.get(idx)
                                && let (Some((_, first_r)), Some((_, last_r))) =
                                    (zones.tabs.first(), zones.tabs.last())
                            {
                                let lo = first_r.x - 6.0;
                                let hi = (last_r.x + last_r.w - cur_r.w + 6.0).max(lo);
                                let drag_x = (logical.x - drag.offset_x).clamp(lo, hi);
                                let cx = drag_x + cur_r.w * 0.5;
                                if idx > 0 && cx < zones.tabs[idx - 1].1.center().x {
                                    self.expanded.visible_tabs.swap(idx, idx - 1);
                                } else if idx + 1 < zones.tabs.len()
                                    && cx > zones.tabs[idx + 1].1.center().x
                                {
                                    self.expanded.visible_tabs.swap(idx, idx + 1);
                                }
                                self.expanded.drag_tab = Some(drag.key);
                                self.expanded.drag_tab_x = drag_x;
                                self.expanded.drag_tab_lift = 1.0;
                                self.dirty = true;
                            }
                            continue;
                        }
                    }
                }
                if !left_down && self.geom.mode != IslandMode::Dragging && !self.compact.play_pressed {
                    self.pointer_press = None;
                    if std::mem::take(&mut self.compact.pet_pressed) {
                        self.dirty = true;
                    }
                    if self.expanded.home.pressed.take().is_some() {
                        self.dirty = true;
                    }
                }
                if self.pointer_press.is_none() && self.geom.expanded {
                    let body = body_bounds(&self.placement.to_client(&self.geom));
                    let logical = self.expanded.layout_point(body, logical);
                    let zones = layout_expanded_hit_zones(body, &self.expanded);
                    let home_hover = zones
                        .home
                        .and_then(|home| home.hit(logical, &self.expanded.home));
                    if home_hover != self.expanded.home.hover {
                        self.expanded.home.hover = home_hover;
                        self.dirty = true;
                    }
                    let over_media = zones
                        .home
                        .is_some_and(|home| HomeLayout::contains(home.media, logical));
                    self.cover_hover.to(if over_media { 1.0 } else { 0.0 }, None, None);
                    let weather_hover = zones.hit_weather(logical);
                    if weather_hover != self.expanded.m4.weather_hover {
                        self.expanded.m4.weather_hover = weather_hover;
                        self.dirty = true;
                    }
                    let clip_hover = zones.hit_clipboard_target(logical);
                    if clip_hover != self.expanded.clipboard_hover {
                        self.expanded.clipboard_hover = clip_hover;
                        self.dirty = true;
                    }
                    let hover = zones.hit_tab(logical);
                    if hover != self.expanded.hover_tab {
                        self.expanded.hover_tab = hover;
                        self.dirty = true;
                    }
                    // Movement inside a single button does not change its
                    // appearance. Invalidate only on a target boundary.
                    if self.expanded.hover_pos != Some(logical) || self.expanded.pointer_down != left_down {
                        let hovered = |p: PointF| (
                            (
                                zones.hit_settings(p),
                                zones.hit_onboarding_skip(p),
                                zones.hit_onboarding_next(p),
                                zones.hit_search(p),
                                zones.hit_knowledge_search_clear(p),
                                zones.hit_message(p),
                                zones.hit_message_action(p),
                                zones.hit_knowledge_filter(p),
                                zones.hit_knowledge_card(p),
                                (
                                    zones.hit_translate_src_lang(p),
                                    zones.hit_translate_swap(p),
                                    zones.hit_translate_dst_lang(p),
                                    zones.hit_translate_engine(p),
                                    zones.hit_translate_submit(p),
                                    zones.hit_translate_source(p),
                                    zones.hit_translate_clipboard(p),
                                    zones.hit_translate_copy(p),
                                ),
                            ),
                            (
                                zones.hit_stocks(p),
                                zones.hit_stock_subtab(p),
                                zones.hit_stock_action(p),
                                zones.hit_stock_research_report(p),
                                zones.hit_control(p, &self.expanded.m4),
                                zones.hit_volume_ratio(p).is_some(),
                                zones.hit_clash_mode(p),
                                zones.hit_media_prev(p),
                                zones.hit_media_play(p),
                                zones.hit_media_next(p),
                                zones.hit_media_timeline(p).is_some(),
                                (
                                    zones.hit_plugin_button(p),
                                    zones.hit_plugin_slider(p).is_some(),
                                ),
                            ),
                        );
                        self.dirty |= self.expanded.pointer_down != left_down
                            || self.expanded.hover_pos.is_none_or(|old| hovered(old) != hovered(logical));
                        self.expanded.hover_pos = Some(logical);
                        self.expanded.pointer_down = left_down;
                    }
                } else if self.pointer_press.is_none()
                    && self.hover_expand
                    && !self.minimized_for_maximize
                    && self.isl_cfg.expand_mode == "hover"
                    && self.geom.mode == IslandMode::Anchored
                    && self.geom.hit_test(self.placement.client_to_display(logical))
                {
                    let local=self.placement.to_client(&self.geom);
                    update_compact_hover(&mut self.compact,&local,logical,&mut self.hover_enter_at,now);
                }
            }
            WinEvent::MouseUp {
                button: MouseButton::Left,
                logical,
                screen,
            } => {
                if std::mem::take(&mut self.expanded.pointer_down) {
                    self.dirty = true;
                }
                if let Some(slider) = self.active_slider.take() {
                    self.pointer_press = None;
                    self.window.release_mouse_capture();
                    let local = self.placement.to_client(&self.geom);
                    if let crate::frame_loop::ActiveSlider::MediaSeek { track, generation } = slider {
                        self.expanded.home.seek_preview = None;
                        self.expanded.home.pressed = None;
                        self.expanded.home.hover = None;
                        self.dirty = true;
                        let body = body_bounds(&local);
                        if self.geom.expanded && !self.fs_hidden
                            && let Some(ratio) = seek_ratio(&self.expanded, body, track, logical, generation, self.lyric_generation)
                        {
                            self.media_timeline.optimistic_seek(ratio, now);
                            self.expanded.home.position = self.media_timeline.current_position(now);
                            let _ = self.media_tx.send(MediaCommand::Seek {
                                app: self.media_app_id.clone(),
                                title: self.compact.media_title.clone(),
                                ratio,
                            });
                        }
                    }
                    if self.geom.expanded
                        && self.isl_cfg.expand_mode == "hover"
                        && !self.expanded.translate.editing
                        && !self.expanded.knowledge_search_open
                        && !local.hit_test(logical)
                    {
                        self.hover_leave_at = Some(now);
                    }
                    continue;
                }
                if let Some(drag) = self.tab_drag.take() {
                    // The pressed tab has already been selected. During its spring,
                    // a different tab can move beneath the same screen coordinate.
                    self.pointer_press = None;
                    if drag.active {
                        self.window.release_mouse_capture();
                        self.expanded.drag_tab = None;
                        self.expanded.drag_tab_lift = 0.0;
                        if self.expanded.visible_tabs != drag.start_order {
                            save_tab_order(&mut self.config, &self.config_path, &self.expanded.visible_tabs);
                        }
                        self.dirty = true;
                    }
                    continue;
                }
                let Some(press) = self.pointer_press.take() else {
                    continue;
                };
                if !self.geom.expanded && self.geom.mode != IslandMode::Dragging {
                    self.window.release_mouse_capture();
                }
                if self.compact.play_pressed {
                    self.compact.play_pressed=false;
                    self.dirty=true;
                }
                let was_pet_pressed = std::mem::take(&mut self.compact.pet_pressed);
                if was_pet_pressed {
                    self.dirty = true;
                }
                if self.expanded.home.pressed.take().is_some() {
                    self.dirty = true;
                }
                if self.geom.mode == IslandMode::Dragging {
                    self.window.release_mouse_capture();
                    self.placement.drag_to(&mut self.geom, screen, press.offset);
                    self.placement.finish_drag(&mut self.geom, &mut self.config, &self.config_path);
                    self.dirty = true;
                    continue;
                }
                let mut local = self.placement.to_client(&self.geom);
                // A click that began on the rim still counts if the animated
                // rim pulled back while the button was held.
                if !self.geom.expanded && !local.hit_test(logical) {
                    local.poke.snap(0.);
                }
                let foreground = IslandWindow::foreground_window();
                if (!press.compact_play() && !press.no_drag && !press.is_click(screen, foreground))
                    || press.foreground != foreground
                    || !local.hit_test(logical)
                {
                    continue;
                }
                let logical = if self.geom.expanded {
                    self.expanded.layout_point(body_bounds(&local), logical)
                } else {
                    logical
                };
                let release = if self.minimized_for_maximize
                    && !self.show_normal_compact
                    && !self.geom.expanded
                {
                    None
                } else {
                    play_target(&local, &self.expanded, &self.compact, logical)
                };
                if press.play.is_some() {
                    if let Some((app, title)) =
                        press.play_command(release, &self.media_app_id, &self.compact.media_title)
                    {
                        self.request_playback(app, title, now);
                    }
                    continue;
                }
                if release.is_none() {
                    if self.geom.expanded {
                        let bb = body_bounds(&local);
                        let zones = layout_expanded_hit_zones(bb, &self.expanded);
                        if zones.hit_settings(logical) {
                            self.settings_request =
                                Some(if self.expanded.active_tab == PageKey::Knowledge {
                                    "knowledge"
                                } else {
                                    ""
                                });
                        } else if zones.hit_knowledge_search_clear(logical) {
                            self.expanded.knowledge_query.clear();
                            self.expanded.knowledge_search_open = false;
                            self.expanded.knowledge_search_select_all = false;
                            self.expanded.knowledge_scroll = 0.0;
                            self.window.set_text_focus(false);
                            if let Some(store) = &self.knowledge_store {
                                sync_knowledge_views(store, &mut self.expanded);
                            }
                            self.dirty = true;
                        } else if zones.hit_search(logical) {
                            self.expanded.knowledge_search_open = true;
                            self.expanded.knowledge_search_select_all = false;
                            self.hover_leave_at = None;
                            if let Some(sr) = zones.knowledge_search_btn {
                                // Anchor IME below the expanded search input box.
                                let x = (sr.x + sr.w - 160.0).max(16.0);
                                self.window.set_ime_position(x, sr.y + sr.h + 4.0);
                            }
                            self.window.set_text_focus(true);
                            self.dirty = true;
                        } else if zones.hit_tab(logical).is_some() {
                            // Ignore releases which started outside the navigation strip.
                            continue;
                        } else if let PageKey::Plugin(plugin_id) = self.expanded.active_tab {
                            if let Some(btn_id) = zones.hit_plugin_button(logical) {
                                let btn_id = btn_id.to_owned();
                                self.handle_plugin_event(
                                    plugin_id,
                                    wisland_sdk::PluginEvent::Click { id: btn_id },
                                    now,
                                );
                            } else if let Some((slider_id, value)) =
                                zones.hit_plugin_slider(logical)
                            {
                                let slider_id = slider_id.to_owned();
                                self.handle_plugin_event(
                                    plugin_id,
                                    wisland_sdk::PluginEvent::SliderChange {
                                        id: slider_id,
                                        value,
                                    },
                                    now,
                                );
                            }
                        } else if let Some(action) = zones.hit_weather(logical) {
                            match action {
                                WeatherAction::City(index) => {
                                    self.weather_selected = index;
                                    weather_ui::sync_views(
                                        &self.weather_cities,
                                        &self.weather_data,
                                        self.weather_selected,
                                        &mut self.expanded,
                                        &mut self.compact,
                                    );
                                }
                                WeatherAction::Add if !self.weather_add_busy => {
                                    if let Some(query) = prompt_text(
                                        self.window.hwnd(),
                                        "添加城市 · 城市名 / 纬度,经度",
                                        "",
                                        false,
                                    ) {
                                        let query = query.trim().to_owned();
                                        if !query.is_empty() {
                                            self.weather_add_busy = true;
                                            self.weather_status_until = None;
                                            self.expanded.m4.weather_status =
                                                format!("正在查找 {query}…");
                                            let tx = self.tx.clone();
                                            self.rt.spawn(async move {
                                                let result =
                                                    weather_ui::resolve_city(&query).await;
                                                let _ =
                                                    tx.send(AsyncMsg::WeatherCityAdded(result));
                                            });
                                        }
                                    }
                                }
                                WeatherAction::More => {
                                    if let Some(city) =
                                        weather_ui::choose_city(&self.window, &self.config)
                                        && let Some(index) =
                                            self.weather_cities.iter().position(|entry| {
                                                weather_ui::same_city(entry, &city)
                                            })
                                    {
                                        self.weather_selected = index;
                                        weather_ui::sync_views(
                                            &self.weather_cities,
                                            &self.weather_data,
                                            self.weather_selected,
                                            &mut self.expanded,
                                            &mut self.compact,
                                        );
                                    }
                                }
                                WeatherAction::Refresh => {
                                    self.weather_refresh = true;
                                    if !self.weather_add_busy {
                                        self.expanded.m4.weather_status = "正在刷新…".into();
                                        self.weather_status_until =
                                            Some(now + Duration::from_secs(2));
                                    }
                                }
                                WeatherAction::Add => {}
                            }
                            self.dirty = true;
                        } else if let Some(action) = zones.hit_message_action(logical) {
                            if action == 1 {
                                for (_, _, count) in &mut self.expanded.m4.msg_counts {
                                    *count = 0;
                                }
                                self.expanded.m4.msg_history.clear();
                                self.compact.badges.clear();
                                self.expanded.msg_badge_count = 0;
                            } else {
                                let mut items: Vec<TrayMenuItem> = crate::settings_input::MESSAGE_MODULES
                                    .iter()
                                    .enumerate()
                                    .map(|(i, (key, label))| {
                                        let active = self.message_kinds.iter().any(|k| k == key);
                                        TrayMenuItem::Command {
                                            id: (i + 1) as u16,
                                            label: if active {
                                                format!("✓ {label}")
                                            } else {
                                                format!("+ {label}")
                                            },
                                        }
                                    })
                                    .collect();
                                let settings_id = (items.len() + 1) as u16;
                                items.push(TrayMenuItem::Separator);
                                items.push(TrayMenuItem::Command {
                                    id: settings_id,
                                    label: "更多消息设置...".into(),
                                });
                                if let Some(choice) = self.window.choose_menu(&items) {
                                    if choice == settings_id {
                                        self.settings_request = Some("notify");
                                    } else if let Some(&(key, _)) =
                                        crate::settings_input::MESSAGE_MODULES.get((choice - 1) as usize)
                                    {
                                        let mut mods = crate::config_sync::extract_string_list(
                                            &self.config,
                                            "notify.modules",
                                        );
                                        if let Some(pos) = mods.iter().position(|k| k == key) {
                                            if mods.len() > 1 {
                                                mods.remove(pos);
                                                if key == "dsh" {
                                                    self.config.set("dsh.enabled", serde_json::json!(false));
                                                }
                                            }
                                        } else {
                                            mods.push(key.to_owned());
                                            if key == "dsh" {
                                                self.config.set("dsh.enabled", serde_json::json!(true));
                                            }
                                        }
                                        self.config.set("notify.modules", serde_json::json!(mods));
                                        let _ = self.config.save(&self.config_path);
                                        crate::config_sync::sync_message_modules(
                                            &self.config,
                                            &mut self.expanded,
                                            &mut self.compact,
                                            &mut self.message_kinds,
                                            &mut self.body_preview,
                                        );
                                        self.notify_worker.abort();
                                        self.notify_worker = crate::workers::spawn_notifications(
                                            &self.rt,
                                            &self.config,
                                            &self.tx,
                                        );
                                    }
                                }
                            }
                            self.dirty = true;
                        } else if let Some(kind) = zones.hit_message(logical) {
                            self.activations.request(&self.rt, &self.tx, kind, true, now, activation_task(&self.config, kind));
                        } else if let Some(target) = zones
                            .home
                            .and_then(|home| home.hit(logical, &self.expanded.home))
                        {
                            match target {
                                HomeTarget::Previous if !self.expanded.home.can_prev => continue,
                                HomeTarget::Play if !self.expanded.home.can_play_pause => continue,
                                HomeTarget::Next if !self.expanded.home.can_next => continue,
                                // Only a captured press on the timeline can commit a seek.
                                HomeTarget::Seek => continue,
                                HomeTarget::Previous => {
                                    let _ = self.media_tx.send(MediaCommand::Previous {
                                        app: self.media_app_id.clone(),
                                        title: self.compact.media_title.clone(),
                                    });
                                }
                                HomeTarget::Play => {
                                    self.request_playback(
                                        self.media_app_id.clone(), self.compact.media_title.clone(), now,
                                    );
                                }
                                HomeTarget::Next => {
                                    let _ = self.media_tx.send(MediaCommand::Next {
                                        app: self.media_app_id.clone(),
                                        title: self.compact.media_title.clone(),
                                    });
                                }
                                HomeTarget::Pet => {
                                    self.pet.tap(now);
                                    self.dirty = true;
                                }
                                HomeTarget::Pin => {
                                    let new_pinned = !self.expanded.home.pinned;
                                    let new_mode = if new_pinned { "always" } else { "hover" };
                                    self.isl_cfg.expand_mode = new_mode.to_owned();
                                    self.expanded.home.pinned = new_pinned;
                                    self.config.set(
                                        "island.expand_mode",
                                        serde_json::Value::String(new_mode.to_owned()),
                                    );
                                    self.config.set(
                                        "island.pinned",
                                        serde_json::Value::Bool(new_pinned),
                                    );
                                    let _ = self.config.save(&self.config_path);
                                    self.hover_enter_at = None;
                                    self.hover_leave_at = None;
                                    self.dirty = true;
                                }
                                HomeTarget::Passthrough => {
                                    self.passthrough = !self.passthrough;
                                    self.window.set_passthrough(self.passthrough);
                                    self.expanded.home.passthrough = self.passthrough;
                                    self.config.set(
                                        "island.passthrough",
                                        serde_json::Value::Bool(self.passthrough),
                                    );
                                    let _ = self.config.save(&self.config_path);
                                    if self.passthrough && self.geom.expanded && !self.expanded.home.pinned {
                                        self.geom.set_expanded(
                                            false,
                                            page_content_height(&self.expanded) * self.scale,
                                        );
                                    }
                                    self.dirty = true;
                                }
                                HomeTarget::Mute => {
                                    let next_muted = !self.expanded.home.muted;
                                    if self.audio.set_muted(next_muted) {
                                        self.expanded.home.muted = next_muted;
                                        self.compact.muted = next_muted;
                                        self.last_vol_key = Some((self.expanded.volume_pct, next_muted));
                                        self.dirty = true;
                                    }
                                }
                                HomeTarget::Settings => {
                                    self.settings_request = Some("");
                                }
                                HomeTarget::TimerPreset(mins) => {
                                    let chosen = if mins > 0 {
                                        Some((mins * 60, mins == 5))
                                    } else {
                                        wisland_win32::prompt_duration(
                                            self.window.hwnd(),
                                            15 * 60,
                                        )
                                    };
                                    if let Some((total_s, is_break)) = chosen {
                                        self.pomodoro.start_seconds(total_s, is_break, now);
                                        let view = self.pomodoro.view();
                                        self.compact.timer = view.clone();
                                        self.expanded.home.timer = view;
                                        self.dirty = true;
                                    }
                                }
                                HomeTarget::TimerToggle => {
                                    self.pomodoro.toggle_pause(now);
                                    let view = self.pomodoro.view();
                                    self.compact.timer = view.clone();
                                    self.expanded.home.timer = view;
                                    self.dirty = true;
                                }
                                HomeTarget::TimerReset => {
                                    self.pomodoro.reset();
                                    self.compact.timer = None;
                                    self.expanded.home.timer = None;
                                    self.dirty = true;
                                }
                                HomeTarget::AddLauncher => {
                                    if let Some(path) =
                                        pick_open_file(self.window.hwnd(), "添加应用或文件")
                                        && home_state::add_launcher_item(&mut self.config, &path)
                                    {
                                        let _ = self.config.save(&self.config_path);
                                        self.expanded.home.launcher =
                                            home_state::extract_home_launchers(&self.config);
                                        self.launcher_icons_pending = true;
                                        self.dirty = true;
                                    }
                                }
                                HomeTarget::Launcher(index) => {
                                    let _ = home_state::launch_home_item(&self.config, index);
                                }
                            }
                        } else if let Some(action) = zones.hit_stocks(logical) {
                            match action {
                                StocksAction::Subtab(sub) => {
                                    self.expanded.m4.stock_subtab = sub;
                                }
                                StocksAction::Market(m) => {
                                    select_market(&mut self.expanded.m4, m);
                                }
                                StocksAction::SelectStock(code) => {
                                    if self.expanded
                                        .m4
                                        .stock_selected
                                        .as_deref()
                                        .is_some_and(|sel| sel.eq_ignore_ascii_case(&code))
                                    {
                                        self.expanded.m4.stock_selected = None;
                                        self.expanded.m4.stock_minute_points.clear();
                                        self.expanded.m4.stock_minute_loading = false;
                                    } else {
                                        let sym_hint = self.expanded
                                            .m4
                                            .stocks
                                            .iter()
                                            .find(|s| s.code.eq_ignore_ascii_case(&code))
                                            .map(|s| s.sym.clone());
                                        self.expanded.m4.stock_selected = Some(code.clone());
                                        self.expanded.m4.stock_minute_points.clear();
                                        self.expanded.m4.stock_minute_loading = true;
                                        self.minute_request_id += 1;
                                        let req_id = self.minute_request_id;
                                        let tx = self.tx.clone();
                                        self.rt.spawn(async move {
                                            let points = match StockService::new() {
                                                Ok(svc) => svc
                                                    .fetch_minute(&code, sym_hint.as_deref())
                                                    .await
                                                    .unwrap_or_default(),
                                                Err(_) => Vec::new(),
                                            };
                                            let _ = tx.send(AsyncMsg::StockMinute(
                                                req_id, code, points,
                                            ));
                                        });
                                    }
                                }
                                StocksAction::DetailClose => {
                                    self.expanded.m4.stock_selected = None;
                                    self.expanded.m4.stock_minute_points.clear();
                                    self.expanded.m4.stock_minute_loading = false;
                                }
                                StocksAction::ResearchSection(idx) => {
                                    self.expanded.m4.research_active_section = idx;
                                }
                                StocksAction::ResearchOpenFull => {
                                    if let Some(report) = &self.research_report {
                                        view_text(
                                            self.window.hwnd(),
                                            "个股研究报告",
                                            report,
                                        );
                                    }
                                }
                                StocksAction::DetailRemove(code) => {
                                    let mut list =
                                        extract_string_list(&self.config, "stocks.watchlist");
                                    list.retain(|c| !c.eq_ignore_ascii_case(&code));
                                    self.config.set("stocks.watchlist", serde_json::json!(list));
                                    if let Err(error) = self.config.save(&self.config_path) {
                                        warn!(%error, "could not save watchlist");
                                    }
                                    self.expanded
                                        .m4
                                        .stocks
                                        .retain(|s| !s.code.eq_ignore_ascii_case(&code));
                                    self.expanded.m4.stock_selected = None;
                                    self.expanded.m4.stock_minute_points.clear();
                                    self.expanded.m4.stock_minute_loading = false;
                                    self.expanded.m4.stock_status = format!("已移除 {code}");
                                    self.stocks_worker.abort();
                                    self.stocks_worker = spawn_stocks(
                                        &self.rt,
                                        &self.config,
                                        self.config.get_bool("features.stocks").unwrap_or(true),
                                        &self.stocks_wake,
                                        &self.tx,
                                    );
                                }
                                StocksAction::DetailResearch(code) => {
                                    self.expanded.m4.stock_subtab = 4;
                                    if !self.expanded.m4.research_running {
                                        self.research_report = None;
                                        start_research(
                                            &self.rt,
                                            &self.tx,
                                            &self.config,
                                            &mut self.expanded.m4,
                                            code,
                                        );
                                    }
                                }
                                StocksAction::ActionBtn => match self.expanded.m4.stock_subtab {
                                    0 => {
                                        if let Some(query) = prompt_text(
                                            self.window.hwnd(),
                                            "添加自选股（输入代码、名称或拼音，如 600519 / 茅台 / QQQ / 腾讯）",
                                            "",
                                            false,
                                        ) {
                                            let query = query.trim().to_owned();
                                            if !query.is_empty() {
                                                if let Some((code, market)) =
                                                    normalize_stock_code(&query)
                                                {
                                                    let _ = self.tx.send(
                                                        AsyncMsg::StockSearchAdded(Ok((
                                                            code,
                                                            String::new(),
                                                            market.to_owned(),
                                                        ))),
                                                    );
                                                } else {
                                                    self.expanded.m4.stock_status =
                                                        format!("正在搜索 “{query}”…");
                                                    let tx = self.tx.clone();
                                                    self.rt.spawn(async move {
                                                        let outcome = match StockService::new()
                                                        {
                                                            Ok(svc) => match svc
                                                                .search(&query)
                                                                .await
                                                            {
                                                                Ok(hits) => {
                                                                    if let Some(first) =
                                                                        hits.into_iter().next()
                                                                    {
                                                                        Ok((
                                                                            first.code,
                                                                            first.name,
                                                                            first.market,
                                                                        ))
                                                                    } else {
                                                                        Err(format!(
                                                                            "未找到与“{query}”匹配的股票"
                                                                        ))
                                                                    }
                                                                }
                                                                Err(_) => Err(
                                                                    "股票搜索失败，请稍后重试"
                                                                        .into(),
                                                                ),
                                                            },
                                                            Err(_) => {
                                                                Err("搜索服务初始化失败".into())
                                                            }
                                                        };
                                                        let _ = tx.send(
                                                            AsyncMsg::StockSearchAdded(outcome),
                                                        );
                                                    });
                                                }
                                            }
                                        }
                                    }
                                    1 => {
                                        let initial = if self.fund_code.is_empty() {
                                            "纳斯达克100ETF联接"
                                        } else {
                                            self.fund_code.as_str()
                                        };
                                        if let Some(query) = prompt_text(
                                            self.window.hwnd(),
                                            "查询场外基金（输入基金名称或六位代码，如 纳斯达克100ETF联接 / 006479）",
                                            initial,
                                            false,
                                        ) {
                                            let query = query.trim().to_owned();
                                            if !query.is_empty() {
                                                self.fund_request_id += 1;
                                                self.expanded.m4.fund_watch.status =
                                                    format!("正在查询 {query}…");
                                                self.expanded.m4.stock_details[0] =
                                                    vec![format!("正在查询 {query}…")];
                                                query_fund(&self.rt, self.fund_request_id, query, &self.tx);
                                            }
                                        }
                                    }
                                    2 if valid_code(&self.fund_code) => {
                                        let result = funds::read_ledger(&self.ledger_path).and_then(
                                            |ledger| {
                                                let entries = ledger
                                                    .get(&self.fund_code)
                                                    .map_or(&[][..], Vec::as_slice);
                                                let caption = format!(
                                                    "{} 定投记录，每行填写 YYYY-MM-DD 金额 份额",
                                                    self.fund_code
                                                );
                                                let Some(text) = prompt_text(
                                                    self.window.hwnd(),
                                                    &caption,
                                                    &funds::edit_text(entries),
                                                    true,
                                                ) else {
                                                    return Ok(ledger);
                                                };
                                                funds::replace_entries(
                                                    &self.ledger_path,
                                                    &self.fund_code,
                                                    entries,
                                                    &text,
                                                )
                                            },
                                        );
                                        self.expanded.m4.stock_details[1] = funds::ledger_lines(
                                            result,
                                            &self.fund_code,
                                            self.fund_quote.as_ref(),
                                        );
                                    }
                                    3 if valid_code(&self.fund_code) => {
                                        let end = Local::now().date_naive();
                                        let start = end - chrono::Days::new(365);
                                        let initial = format!("{start} {end} 10000 0.15");
                                        let caption = "定投模拟，依次填写起始日期 结束日期 总预算 申购费率%";
                                        if let Some(text) = prompt_text(
                                            self.window.hwnd(),
                                            caption,
                                            &initial,
                                            false,
                                        ) {
                                            self.simulation_request_id += 1;
                                            match funds::simulation_request(&text) {
                                                Ok(request) => {
                                                    self.expanded.m4.stock_details[2] =
                                                        vec!["正在读取历史净值…".into()];
                                                    let tx = self.tx.clone();
                                                    let code = self.fund_code.clone();
                                                    let request_id = self.simulation_request_id;
                                                    self.rt.spawn(async move {
                                                        let lines =
                                                            match simulate(&code, request).await
                                                            {
                                                                Ok(result) => {
                                                                    funds::simulation_lines(
                                                                        &code, result,
                                                                    )
                                                                }
                                                                Err(error) => vec![error],
                                                            };
                                                        let _ = tx.send(
                                                            AsyncMsg::FundSimulation(
                                                                request_id, code, lines,
                                                            ),
                                                        );
                                                    });
                                                }
                                                Err(error) => {
                                                    self.expanded.m4.stock_details[2] = vec![error]
                                                }
                                            }
                                        }
                                    }
                                    2 | 3 => {
                                        self.expanded.m4.stock_details
                                            [self.expanded.m4.stock_subtab - 1] =
                                            vec!["请先在「基金盯盘」查询基金".into()];
                                    }
                                    4 if !self.expanded.m4.research_running => {
                                        let active_m =
                                            stock_market_key(self.expanded.m4.stock_market);
                                        let default = self.expanded
                                            .m4
                                            .stock_selected
                                            .as_deref()
                                            .or_else(|| {
                                                self.expanded
                                                    .m4
                                                    .stocks
                                                    .iter()
                                                    .find(|s| s.market == active_m)
                                                    .map(|s| s.code.as_str())
                                            })
                                            .or_else(|| {
                                                self.expanded
                                                    .m4
                                                    .stocks
                                                    .first()
                                                    .map(|s| s.code.as_str())
                                            })
                                            .unwrap_or("usQQQ");
                                        if let Some(code) = prompt_text(
                                            self.window.hwnd(),
                                            "输入要研究的股票代码（如 usQQQ / usNVDA / hk00700）",
                                            default,
                                            false,
                                        ) {
                                            self.research_report = None;
                                            start_research(
                                                &self.rt,
                                                &self.tx,
                                                &self.config,
                                                &mut self.expanded.m4,
                                                code,
                                            );
                                        }
                                    }
                                    _ => {}
                                },
                            }
                            self.dirty = true;
                        } else if zones.hit_stock_research_report(logical)
                            && let Some(report) = &self.research_report
                        {
                            view_text(self.window.hwnd(), "个股研究报告", report);
                        } else if let Some(action) = zones.hit_control(logical, &self.expanded.m4) {
                            self.handle_control_action(action);
                        } else if let Some(filter) = zones.hit_knowledge_filter(logical) {
                            self.expanded.knowledge_filter = filter.to_owned();
                            self.expanded.knowledge_offset = 0;
                            self.expanded.knowledge_scroll = 0.0;
                            if let Some(store) = &self.knowledge_store {
                                sync_knowledge_views(store, &mut self.expanded);
                            }
                            self.dirty = true;
                        } else if let Some(id) = zones.hit_knowledge_card(logical)
                            && let Some(task) = self.knowledge_store
                                .as_ref()
                                .and_then(|store| store.get(id).ok().flatten())
                        {
                            if self.expanded.knowledge_search_open {
                                self.expanded.knowledge_search_open = false;
                                self.expanded.knowledge_search_select_all = false;
                                self.window.set_text_focus(false);
                            }
                            open_knowledge_in_obsidian(&self.config, &task);
                            self.dirty = true;
                        } else if let Some(target) = zones.hit_clipboard_target(logical) {
                            if let Some(store) = &mut self.clip_store {
                                match target {
                                    ClipboardTarget::Clear => {
                                        if store.clear_unpinned() {
                                            if let Err(error) = store.save(&self.clip_path) {
                                                warn!(%error, "could not save clipboard history");
                                            }
                                            self.expanded.clipboard_scroll = 0.0;
                                            sync_clipboard_views(
                                                store,
                                                &self.clip_path,
                                                &mut self.expanded,
                                            );
                                            self.dirty = true;
                                        }
                                    }
                                    ClipboardTarget::Pin(clip_id) => {
                                        store.toggle_pin(&clip_id);
                                        if let Err(error) = store.save(&self.clip_path) {
                                            warn!(%error, "could not save clipboard history");
                                        }
                                        sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
                                        self.dirty = true;
                                    }
                                    ClipboardTarget::Delete(clip_id) => {
                                        store.remove(&clip_id);
                                        if let Err(error) = store.save(&self.clip_path) {
                                            warn!(%error, "could not save clipboard history");
                                        }
                                        sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
                                        self.dirty = true;
                                    }
                                    ClipboardTarget::Copy(clip_id) => {
                                        if let Some(item) =
                                            store.items().iter().find(|item| item.id == clip_id)
                                            && item.copy_to_clipboard(&self.clip_path)
                                        {
                                            self.last_clip_sequence = clipboard_sequence();
                                            self.expanded.clipboard_copied_id = Some(clip_id);
                                            self.clipboard_copied_until =
                                                Some(now + Duration::from_millis(900));
                                            self.dirty = true;
                                        }
                                    }
                                }
                            }
                        } else if zones.hit_translate_src_lang(logical)
                            && !self.expanded.translate.busy
                        {
                            let mut labels: Vec<String> = Vec::with_capacity(LANGUAGES.len() + 1);
                            labels.push("自动检测".to_owned());
                            labels.extend(LANGUAGES.iter().map(|l| l.label.to_owned()));
                            if let Some(idx) = crate::settings_input::choose(&self.window, &labels) {
                                let code = if idx == 0 {
                                    "auto"
                                } else {
                                    LANGUAGES[idx - 1].code
                                };
                                self.config
                                    .set("translate.source_language", serde_json::json!(code));
                                let _ = self.config.save(&self.config_path);
                                crate::translation::sync_view(&self.config, &mut self.expanded.translate);
                                let src = self.expanded.translate.source_text.clone();
                                if !src.trim().is_empty() {
                                    spawn_translation(
                                        &self.rt,
                                        &self.config,
                                        src,
                                        &mut self.expanded,
                                        &self.tx,
                                    );
                                }
                                self.dirty = true;
                            }
                        } else if zones.hit_translate_dst_lang(logical)
                            && !self.expanded.translate.busy
                        {
                            let labels: Vec<String> =
                                LANGUAGES.iter().map(|l| l.label.to_owned()).collect();
                            if let Some(idx) = crate::settings_input::choose(&self.window, &labels) {
                                let code = LANGUAGES[idx].code;
                                self.config
                                    .set("translate.target_language", serde_json::json!(code));
                                let _ = self.config.save(&self.config_path);
                                crate::translation::sync_view(&self.config, &mut self.expanded.translate);
                                let src = self.expanded.translate.source_text.clone();
                                if !src.trim().is_empty() {
                                    spawn_translation(
                                        &self.rt,
                                        &self.config,
                                        src,
                                        &mut self.expanded,
                                        &self.tx,
                                    );
                                }
                                self.dirty = true;
                            }
                        } else if zones.hit_translate_swap(logical)
                            && !self.expanded.translate.busy
                        {
                            let cur_src = self.expanded.translate.source_lang_code.clone();
                            let cur_dst = self.expanded.translate.target_lang_code.clone();
                            let (new_src, new_dst) = if cur_src == "auto" {
                                let flipped = if matches!(cur_dst.as_str(), "zh-CN" | "zh-TW") {
                                    "en"
                                } else {
                                    "zh-CN"
                                };
                                ("auto".to_owned(), flipped.to_owned())
                            } else {
                                (cur_dst, cur_src)
                            };
                            self.config
                                .set("translate.source_language", serde_json::json!(new_src));
                            self.config
                                .set("translate.target_language", serde_json::json!(new_dst));
                            let _ = self.config.save(&self.config_path);
                            crate::translation::sync_view(&self.config, &mut self.expanded.translate);
                            let src = self.expanded.translate.source_text.clone();
                            if !src.trim().is_empty() {
                                spawn_translation(
                                    &self.rt,
                                    &self.config,
                                    src,
                                    &mut self.expanded,
                                    &self.tx,
                                );
                            }
                            self.dirty = true;
                        } else if zones.hit_translate_engine(logical)
                            && !self.expanded.translate.busy
                        {
                            let next = TranslateEngine::from_id(&self.expanded.translate.engine_id)
                                .next();
                            self.config
                                .set("translate.engine", serde_json::json!(next.id()));
                            let _ = self.config.save(&self.config_path);
                            crate::translation::sync_view(&self.config, &mut self.expanded.translate);
                            let src = self.expanded.translate.source_text.clone();
                            if !src.trim().is_empty() {
                                spawn_translation(
                                    &self.rt,
                                    &self.config,
                                    src,
                                    &mut self.expanded,
                                    &self.tx,
                                );
                            }
                            self.dirty = true;
                        } else if zones.hit_translate_copy(logical) {
                            if write_clipboard_text(&self.expanded.translate.result_text) {
                                self.expanded.translate.copied = true;
                                self.dirty = true;
                            }
                        } else if zones.hit_translate_submit(logical)
                            && !self.expanded.translate.busy
                        {
                            self.expanded.translate.editing = false;
                            self.expanded.translate.select_all = false;
                            self.window.set_text_focus(false);
                            let text = self.expanded.translate.source_text.clone();
                            spawn_translation(&self.rt, &self.config, text, &mut self.expanded, &self.tx);
                            self.dirty = true;
                        } else if zones.hit_translate_source(logical)
                            && !self.expanded.translate.busy
                        {
                            self.expanded.translate.editing = true;
                            self.expanded.translate.select_all = false;
                            self.hover_leave_at = None;
                            if let Some(src_r) = zones.translate_source {
                                self.window.set_ime_position(src_r.x + 16.0, src_r.y + 54.0);
                            }
                            self.window.set_text_focus(true);
                            self.dirty = true;
                        } else if zones.hit_translate_clipboard(logical) {
                            self.expanded.translate.editing = false;
                            self.expanded.translate.select_all = false;
                            self.window.set_text_focus(false);
                            if let Some(txt) = read_clipboard_text() {
                                spawn_translation(&self.rt, &self.config, txt, &mut self.expanded, &self.tx);
                                self.dirty = true;
                            }
                        } else if self.expanded.translate.editing || self.expanded.knowledge_search_open {
                            self.expanded.translate.editing = false;
                            self.expanded.translate.select_all = false;
                            self.expanded.knowledge_search_open = false;
                            self.expanded.knowledge_search_select_all = false;
                            self.window.set_text_focus(false);
                            self.dirty = true;
                        }
                    } else if self.compact.mode == CompactViewMode::Activity
                        && self.pending_update.is_some()
                        && !self.update_installing
                        && self.activity_open_path.is_none()
                    {
                        self.start_pending_update(now);
                    } else if self.compact.mode == CompactViewMode::Activity
                        && let Some(path) = self.activity_open_path.take()
                    {
                        let _ = launch_app(&path.to_string_lossy());
                        self.activity_until = None;
                        self.dirty = true;
                    } else if self.minimized_for_maximize && !self.show_normal_compact {
                        self.show_normal_compact = true;
                        self.dirty = true;
                    } else if was_pet_pressed
                        && self.compact.in_pet_zone(body_bounds(&local), local.edge, logical)
                    {
                        self.pet.tap(now);
                        self.rotation_elapsed = Duration::ZERO;
                        self.dirty = true;
                    } else if self.isl_cfg.expand_mode != "never"
                        && !self.compact.in_play_zone(body_bounds(&local), local.edge, logical)
                        && !self.compact.in_pet_zone(body_bounds(&local), local.edge, logical)
                    {
                        self.geom.set_expanded(true, page_content_height(&self.expanded) * self.scale);
                        self.dirty = true;
                    }
                }
            }
            WinEvent::CancelPointer => {
                self.dirty |= self.expanded.home.seek_preview.take().is_some();
                self.dirty |= std::mem::take(&mut self.expanded.pointer_down);
                if self.active_slider.take().is_some() {
                    self.window.release_mouse_capture();
                }
                if let Some(drag) = self.tab_drag.take()
                    && drag.active
                {
                    self.window.release_mouse_capture();
                    self.expanded.drag_tab = None;
                    self.expanded.drag_tab_lift = 0.0;
                    if self.expanded.visible_tabs != drag.start_order {
                        save_tab_order(&mut self.config, &self.config_path, &self.expanded.visible_tabs);
                    }
                    self.dirty = true;
                }
                self.dirty |= std::mem::take(&mut self.compact.play_pressed);
                self.dirty |= std::mem::take(&mut self.compact.pet_pressed);
                self.pointer_press = None;
                self.hover_enter_at = None;
                if self.expanded.home.pressed.take().is_some() {
                    self.dirty = true;
                }
                if self.geom.mode == IslandMode::Dragging {
                    self.placement.finish_drag(&mut self.geom, &mut self.config, &self.config_path);
                    self.dirty = true;
                }
            }
            WinEvent::MouseLeave => {
                self.dirty|=std::mem::take(&mut self.compact.play_hover);
                self.dirty |= std::mem::take(&mut self.compact.pet_pressed);
                self.dirty |= self.expanded.hover_tab.take().is_some();
                self.dirty |= self.expanded.hover_pos.take().is_some();
                self.dirty |= std::mem::take(&mut self.expanded.pointer_down);
                self.dirty |= self.expanded.m4.weather_hover.take().is_some();
                self.dirty |= self.expanded.clipboard_hover.take().is_some();
                self.dirty |= self.expanded.home.hover.take().is_some();
                self.dirty |= self.expanded.home.pressed.take().is_some();
                self.cover_hover.to(0.0, None, None);
                self.hover_enter_at = None;
                if (self.geom.expanded || (self.minimized_for_maximize && self.show_normal_compact))
                    && self.geom.mode != IslandMode::Dragging
                    && !self.expanded.translate.editing
                    && !self.expanded.knowledge_search_open
                    && self.isl_cfg.expand_mode == "hover"
                {
                    self.hover_leave_at = Some(now);
                }
            }
            WinEvent::DisplayChanged => {
                self.refresh_display_timing();
                if let Some(surface) = &mut self.composition {
                    surface.adapter.schedule(now);
                }
                self.backdrop_needs_refresh = true;
                self.dirty = true;
            }
            WinEvent::DpiChanged { scale: new_dpi } => {
                if self.geom.mode == IslandMode::Anchored {
                    self.placement.dpi = new_dpi;
                }
                self.backdrop_needs_refresh = true;
                self.refresh_display_timing();
                if self.renderer.is_layered() {
                    let (pw, ph) = self.window.physical_size();
                    self.renderer.resize(pw, ph, new_dpi);
                }
                self.dirty = true;
            }
            WinEvent::ShellFlash { hwnd } => {
                if !is_shell_flash_candidate(hwnd) {
                    continue;
                }
                let exe = exe_name_of_hwnd(hwnd);
                if let Some(app) = self.flash_processes.get(&exe) {
                    let deduped = self.last_flash_by_kind
                        .get(&app.kind)
                        .is_some_and(|prev| now.duration_since(*prev) < Duration::from_secs(8));
                    if !deduped {
                        self.last_flash_by_kind.insert(app.kind.clone(), now);
                        let ts = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs_f64();
                        let _ = self.tx.send(AsyncMsg::Notifications(vec![NotificationItem {
                            id: 0,
                            kind: app.kind.clone(),
                            name: app.name.clone(),
                            sender: String::new(),
                            body: String::new(),
                            app_id: exe,
                            timestamp: ts,
                        }]));
                    }
                }
            }
            WinEvent::PowerChanged => {
                if self.config.get_bool("system.hardware_capsules").unwrap_or(true)
                    && let Some(power) = wisland_win32::query_power_status()
                {
                    let prev = self.last_power;
                    self.last_power = Some(power);
                    let pct = power.percent;
                    let sub = pct.map_or_else(String::new, |v| format!("{v}%"));
                    let progress = pct.map(|v| v as f32 / 100.0);
                    let ac_changed = prev.is_some_and(|p| p.ac_online != power.ac_online);
                    if power.ac_online || pct.is_some_and(|v| v > 25) {
                        self.low_battery_notified = false;
                    }
                    if ac_changed {
                        let (title, accent, dur_ms) = if power.ac_online {
                            let label = if pct == Some(100) { "已充满" } else { "正在充电" };
                            let green = wisland_core::theme::Rgba::rgb(0x30d158);
                            self.breath_color = green;
                            self.breath_until = Some(now + Duration::from_millis(2400));
                            self.geom.breath_alpha.to(1.0, None, None);
                            (label, green, 3200)
                        } else {
                            let col = if pct.is_some_and(|v| v <= 20) {
                                wisland_core::theme::Rgba::rgb(0xff9f0a)
                            } else {
                                self.theme.palette().on
                            };
                            ("使用电池", col, 2600)
                        };
                        self.compact.activity = Some(wisland_render::ActivityBanner {
                            glyph: wisland_core::theme::Glyphs::BOLT,
                            title: title.into(),
                            sub,
                            accent: Some(accent),
                            progress,
                        });
                        self.activity_until = Some(now + Duration::from_millis(dur_ms));
                        self.dirty = true;
                    } else if !power.ac_online
                        && pct.is_some_and(|v| v <= 20)
                        && !self.low_battery_notified
                    {
                        self.low_battery_notified = true;
                        let warn_col = wisland_core::theme::Rgba::rgb(0xff453a);
                        self.breath_color = warn_col;
                        self.breath_until = Some(now + Duration::from_millis(3200));
                        self.geom.breath_alpha.to(1.0, None, None);
                        self.compact.activity = Some(wisland_render::ActivityBanner {
                            glyph: wisland_core::theme::Glyphs::BOLT,
                            title: "电量偏低".into(),
                            sub,
                            accent: Some(warn_col),
                            progress,
                        });
                        self.activity_until = Some(now + Duration::from_millis(4500));
                        self.dirty = true;
                    }
                }
            }
            WinEvent::DeviceChanged { arrived, bluetooth } => {
                let debounced = self
                    .last_device_event
                    .is_some_and(|prev| now.duration_since(prev) < Duration::from_millis(1800));
                if !debounced
                    && self.config.get_bool("system.hardware_capsules").unwrap_or(true)
                {
                    self.last_device_event = Some(now);
                    let kind = if bluetooth { "蓝牙设备" } else { "USB 外设" };
                    self.compact.activity = Some(wisland_render::ActivityBanner {
                        glyph: if bluetooth {
                            wisland_core::theme::Glyphs::BT
                        } else {
                            wisland_core::theme::Glyphs::OPEN
                        },
                        title: format!("{kind}{}", if arrived { "已连接" } else { "已断开" }),
                        sub: String::new(),
                        accent: Some(if arrived {
                            wisland_core::theme::Rgba::rgb(0x30d158)
                        } else {
                            self.theme.palette().on
                        }),
                        progress: None,
                    });
                    self.activity_until = Some(now + Duration::from_millis(2400));
                    self.dirty = true;
                }
            }
            WinEvent::Wake => {
                if self.fs_hidden {
                    self.window.show();
                    self.fs_hidden = false;
                }
                self.show_normal_compact = true;
                if self.passthrough {
                    self.passthrough = false;
                    self.window.set_passthrough(false);
                    self.expanded.home.passthrough = false;
                    self.config.set("island.passthrough", serde_json::Value::Bool(false));
                    let _ = self.config.save(&self.config_path);
                }
                self.hover_enter_at = None;
                self.hover_leave_at = None;
                self.geom.set_expanded(true, page_content_height(&self.expanded) * self.scale);
                self.dirty = true;
            }
            WinEvent::ImePreedit(preedit) if self.expanded.knowledge_search_open => {
                if !preedit.is_empty() && self.expanded.knowledge_search_select_all {
                    self.expanded.knowledge_query.clear();
                    self.expanded.knowledge_search_select_all = false;
                }
                self.expanded.knowledge_ime_preedit = preedit;
                self.dirty = true;
            }
            WinEvent::ImePreedit(preedit) if self.expanded.translate.editing => {
                if !preedit.is_empty() && self.expanded.translate.select_all {
                    self.expanded.translate.source_text.clear();
                    self.expanded.translate.select_all = false;
                }
                self.expanded.translate.ime_preedit = preedit;
                self.dirty = true;
            }
            WinEvent::TextInput(unit) if self.expanded.knowledge_search_open => {
                self.handle_knowledge_search_char(unit);
            }
            WinEvent::Escape if self.expanded.knowledge_search_open => {
                self.expanded.knowledge_search_open = false;
                self.expanded.knowledge_search_select_all = false;
                self.expanded.knowledge_ime_preedit.clear();
                self.window.set_text_focus(false);
                self.dirty = true;
            }
            WinEvent::TextInput(unit) if self.expanded.translate.editing => {
                self.handle_translate_char(unit);
            }
            WinEvent::Escape if self.expanded.translate.editing => {
                self.expanded.translate.editing = false;
                self.expanded.translate.select_all = false;
                self.expanded.translate.ime_preedit.clear();
                self.window.set_text_focus(false);
                self.dirty = true;
            }
            _ => {}
        }
    }

    }
}
