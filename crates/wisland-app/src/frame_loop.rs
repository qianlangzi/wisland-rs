use crate::config_sync::{
    InputRegion, body_bounds, clear_unread_kind, save_tab_order, sync_clipboard_views,
};
use crate::home_state;
use crate::input::{PointerPress, TabDragState, page_content_height};
use crate::knowledge_capture::CaptureRequest;
use crate::notifications;
use crate::placement::Placement;
use crate::settings_panel::SettingsPanel;
use crate::workers::{AsyncMsg, ControlCommand, MediaCommand, PageWake};
use chrono::Local;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::warn;
use wisland_core::config::Config;
use wisland_core::shape::{PointF, RectF};
use wisland_core::state::{IslandGeometry, IslandMode, MINI_DEPTH, MINI_LENGTH};
use wisland_core::theme::{MotionMode, ThemeState};
use wisland_knowledge::KnowledgeStore;
use wisland_render::{
    CompactRenderState, CompactViewMode, ExpandedRenderState, HomeLayout, LiquidGlassRenderer,
    PageKey, WeatherPageView, layout_expanded_hit_zones,
};
use wisland_services::fund_workflows::PublishedNav;
use wisland_services::lyrics::{LyricsService, LyricsTrack, TrackKey};
use wisland_win32::clipboard::{HistoryContent, read_history_item};
use wisland_win32::{
    AudioEndpoint, ClashSnapshot, ClipboardStore, HotkeyManager, IslandWindow, ToastApp,
    clipboard_sequence, foreground_exe_name, query_foreground_state,
};

// Keep the playing contour visible on quiet outputs and devices without a
// usable meter. The volume controls and equalizer still use the real signal.
fn music_wave_level(peak: f32) -> f32 {
    0.30 + 0.37 * peak.max(0.0).sqrt()
}

// Called only for the compact pet or the expanded Home page. The progress
// bar lives on Home. In full motion its ticks also advance the compact rim.
fn pet_needs_redraw(
    pet_changed: bool,
    progress_changed: bool,
    expanded: bool,
    quiet: bool,
) -> bool {
    pet_changed || (progress_changed && (expanded || !quiet))
}

#[test]
fn hidden_progress_can_skip_only_frames_without_a_visible_animation() {
    assert!(!pet_needs_redraw(false, true, false, true));
    assert!(pet_needs_redraw(false, true, true, true));
    assert!(pet_needs_redraw(false, true, false, false));
    assert!(pet_needs_redraw(true, false, false, true));
    assert!(!pet_needs_redraw(false, false, false, false));
}

#[test]
fn playing_wave_moves_even_without_a_meter_and_respects_quiet_motion() {
    let mut geom = IslandGeometry::default();
    let flat = geom.build_paths();
    geom.music_wave = Some((music_wave_level(0.), 0.));
    let first = geom.build_paths();
    geom.music_wave = Some((music_wave_level(0.), 0.2));
    assert_ne!(first, flat);
    assert_ne!(geom.build_paths(), first);
    assert!(music_wave_level(0.2) > music_wave_level(0.));
    assert_eq!(music_wave_level(-0.0001), music_wave_level(0.));
    assert!(music_wave_level(f32::NAN).is_finite());
    geom.motion_mode = MotionMode::Quiet;
    assert_eq!(geom.build_paths(), flat);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompactCycleEntry {
    pub(crate) mode: CompactViewMode,
    pub(crate) seconds: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CompactCycleSchedule {
    pub(crate) entries: Vec<CompactCycleEntry>,
}

pub(crate) fn parse_compact_view_mode(value: &str) -> Option<CompactViewMode> {
    match value.trim() {
        "pet" => Some(CompactViewMode::Pet),
        "clock" => Some(CompactViewMode::Clock),
        "monitor" => Some(CompactViewMode::Monitor),
        "media" | "music" => Some(CompactViewMode::Media),
        _ => None,
    }
}

pub(crate) fn compact_view_fallback(value: &str) -> CompactViewMode {
    parse_compact_view_mode(value).unwrap_or(CompactViewMode::Clock)
}

impl CompactCycleSchedule {
    pub(crate) fn from_config(config: &Config) -> Self {
        let legacy_s = config.get_u64("island.auto_cycle_s").unwrap_or(30);
        if legacy_s == 0 {
            return Self::default();
        }
        let items: Vec<String> = config
            .get("island.compact_cycle_items")
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_else(|| vec!["pet".into(), "clock".into(), "monitor".into()]);
        let durations = config
            .get("island.compact_cycle_durations")
            .and_then(serde_json::Value::as_object);
        let default_for = |mode: CompactViewMode| -> u64 {
            match mode {
                CompactViewMode::Pet => legacy_s.clamp(1, 600),
                CompactViewMode::Clock => ((legacy_s * 2) / 3).clamp(1, 600),
                CompactViewMode::Monitor => (legacy_s / 3).clamp(1, 600),
                CompactViewMode::Media => 15,
                _ => 15,
            }
        };
        let mut entries = Vec::new();
        for key in items {
            let Some(mode) = parse_compact_view_mode(&key) else {
                continue;
            };
            if entries.iter().any(|e: &CompactCycleEntry| e.mode == mode) {
                continue;
            }
            let lookup_key = if mode == CompactViewMode::Media {
                "music"
            } else {
                key.as_str()
            };
            let seconds = durations
                .and_then(|map| {
                    map.get(lookup_key)
                        .or_else(|| {
                            (mode == CompactViewMode::Media)
                                .then(|| map.get("media"))
                                .flatten()
                        })
                        .and_then(serde_json::Value::as_u64)
                })
                .unwrap_or_else(|| default_for(mode))
                .min(600);
            if seconds > 0 {
                entries.push(CompactCycleEntry { mode, seconds });
            }
        }
        Self { entries }
    }

    pub(crate) fn initial_view(&self, fallback: &str) -> CompactViewMode {
        if let Some(first) = self.entries.first() {
            first.mode
        } else {
            compact_view_fallback(fallback)
        }
    }

    pub(crate) fn wheel_hold_seconds(&self) -> u64 {
        self.entries
            .iter()
            .map(|e| e.seconds)
            .min()
            .map_or(15, |s| s.clamp(5, 15))
    }

    pub(crate) fn advance(
        &self,
        current: &mut CompactViewMode,
        shown: &mut Duration,
        visible_time: Duration,
    ) -> bool {
        if self.entries.len() < 2 || visible_time.is_zero() {
            return false;
        }
        let Some(idx) = self.entries.iter().position(|e| e.mode == *current) else {
            *current = self.entries[0].mode;
            *shown = Duration::ZERO;
            return true;
        };
        let duration = Duration::from_secs(self.entries[idx].seconds.clamp(1, 600));
        *shown += visible_time;
        if *shown < duration {
            return false;
        }
        *shown = Duration::ZERO;
        *current = self.entries[(idx + 1) % self.entries.len()].mode;
        true
    }
}

#[test]
fn compact_cycle_supports_custom_items_and_per_view_durations() {
    use CompactViewMode::*;
    let mut cfg = Config::default();
    let schedule = CompactCycleSchedule::from_config(&cfg);
    let mut view = schedule.initial_view("clock");
    assert_eq!(view, Pet);
    let mut shown = Duration::ZERO;
    for (seconds, next) in [(30, Clock), (20, Monitor), (10, Pet)] {
        assert!(!schedule.advance(&mut view, &mut shown, Duration::from_secs(seconds - 1)));
        assert!(!schedule.advance(&mut view, &mut shown, Duration::ZERO));
        assert!(schedule.advance(&mut view, &mut shown, Duration::from_secs(1)));
        assert_eq!(view, next);
    }

    cfg.set(
        "island.compact_cycle_items",
        serde_json::json!(["pet", "monitor"]),
    );
    cfg.set(
        "island.compact_cycle_durations",
        serde_json::json!({"pet": 45, "monitor": 12}),
    );
    let custom = CompactCycleSchedule::from_config(&cfg);
    let mut view = custom.initial_view("clock");
    let mut shown = Duration::ZERO;
    assert_eq!(view, Pet);
    assert!(!custom.advance(&mut view, &mut shown, Duration::from_secs(44)));
    assert!(custom.advance(&mut view, &mut shown, Duration::from_secs(1)));
    assert_eq!(view, Monitor);
    assert!(custom.advance(&mut view, &mut shown, Duration::from_secs(12)));
    assert_eq!(view, Pet);

    cfg.set("island.auto_cycle_s", serde_json::json!(0));
    let disabled = CompactCycleSchedule::from_config(&cfg);
    assert!(disabled.entries.is_empty());
    let mut fixed = Monitor;
    assert!(!disabled.advance(&mut fixed, &mut shown, Duration::from_secs(600)));
    assert_eq!(fixed, Monitor);
}

// Allow a small grab margin during snap-back, when the bridge and drip
// extend outside the body and the anchored window region has been removed.
pub(crate) fn accepts_pointer(geom: &IslandGeometry, point: PointF) -> bool {
    let rect = geom.body_rect();
    let dx = (point.x - rect.center().x).abs() - rect.w * 0.5;
    let dy = (point.y - rect.center().y).abs() - rect.h * 0.5;
    (dx <= 4. && dy <= 4.) || geom.hit_test(point)
}

pub(crate) fn compact_pressure(
    geom: &IslandGeometry,
    cursor: Option<PointF>,
    pressed: bool,
) -> f32 {
    if pressed {
        return 1.;
    }
    let Some(p) = cursor else { return 0. };
    let nx = (p.x - geom.cx.x) / (geom.w.x * 0.5).max(1.);
    let ny = (p.y - geom.cy.x) / (geom.h.x * 0.5).max(1.);
    // Reserve part of the travel for the physical button press.
    0.75 * (1. - nx.hypot(ny)).max(0.).powf(1.4)
}

#[test]
fn pressure_tracks_pointer_depth_without_feeding_back_the_squashed_size() {
    let mut geom = IslandGeometry::default();
    let center = geom.body_rect().center();
    let side = PointF::new(center.x + geom.w.x * 0.25, center.y);
    let hover = compact_pressure(&geom, Some(center), false);
    let partial = compact_pressure(&geom, Some(side), false);
    assert!(0. < partial && partial < hover && hover < compact_pressure(&geom, Some(center), true));
    assert_eq!(compact_pressure(&geom, None, false), 0.);
    assert_eq!(
        compact_pressure(&geom, Some(PointF::new(center.x, 50.)), false),
        0.
    );
    geom.poke.snap(1.);
    assert_eq!(compact_pressure(&geom, Some(center), false), hover);
    geom.begin_drag();
    assert_eq!(geom.poke.x, 0.);
}

#[test]
fn only_the_visible_contour_blocks_clicks_to_other_apps() {
    use wisland_core::shape::Edge;
    let bounds = RectF {
        x: 0.,
        y: 0.,
        w: 900.,
        h: 680.,
    };
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        let (w, h) = if edge.is_horizontal() {
            (160., 36.)
        } else {
            (50., 100.)
        };
        let geom = IslandGeometry::new(bounds, edge, 0.5, w, h);
        let body = crate::config_sync::body_bounds(&geom);
        let c = body.center();
        assert!(accepts_pointer(&geom, c), "{edge:?}");
        // Inside the old padded rectangle, but clearly outside the glass.
        let (outside, near) = if edge.is_horizontal() {
            (
                PointF::new(body.x + body.w + 16., c.y),
                PointF::new(body.x + body.w + 3., c.y),
            )
        } else {
            (
                PointF::new(c.x, body.y + body.h + 16.),
                PointF::new(c.x, body.y + body.h + 3.),
            )
        };
        assert!(!accepts_pointer(&geom, outside), "{edge:?}");
        assert!(
            accepts_pointer(&geom, near),
            "{edge:?} keeps a small grab margin"
        );
    }
}

pub(crate) enum ActiveSlider {
    MediaSeek {
        track: RectF,
        generation: u64,
    },
    Volume(RectF),
    Brightness(RectF),
    Plugin {
        plugin_id: &'static str,
        slider_id: String,
        track: RectF,
    },
}

pub(crate) struct SecondarySprings {
    prev_stock_subtab: usize,
    stock_subtab: wisland_core::spring::Spring,
    stock_subtab_slide: wisland_core::spring::Spring,
    prev_knowledge_filter: usize,
    knowledge_filter: wisland_core::spring::Spring,
    knowledge_filter_slide: wisland_core::spring::Spring,
    prev_stock_market: usize,
    stock_market: wisland_core::spring::Spring,
    prev_research_sec: usize,
    research_sec: wisland_core::spring::Spring,
    prev_clash_mode_idx: usize,
    clash_mode: wisland_core::spring::Spring,
}

impl SecondarySprings {
    pub(crate) fn new(expanded: &ExpandedRenderState) -> Self {
        let pill = || wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
        let slide = || wisland_core::spring::Spring::new(0.0, 380.0, 0.78, 0.004);
        Self {
            prev_stock_subtab: expanded.m4.stock_subtab,
            stock_subtab: pill(),
            stock_subtab_slide: slide(),
            prev_knowledge_filter: 0,
            knowledge_filter: pill(),
            knowledge_filter_slide: slide(),
            prev_stock_market: expanded.m4.stock_market,
            stock_market: pill(),
            prev_research_sec: expanded.m4.research_active_section,
            research_sec: pill(),
            prev_clash_mode_idx: 0,
            clash_mode: pill(),
        }
    }

    pub(crate) fn any_active(&self) -> bool {
        !self.stock_subtab.is_at_rest()
            || !self.stock_subtab_slide.is_at_rest()
            || !self.knowledge_filter.is_at_rest()
            || !self.knowledge_filter_slide.is_at_rest()
            || !self.stock_market.is_at_rest()
            || !self.research_sec.is_at_rest()
            || !self.clash_mode.is_at_rest()
    }

    fn retarget(
        prev: &mut usize,
        next: usize,
        spring: &mut wisland_core::spring::Spring,
        slide: Option<&mut wisland_core::spring::Spring>,
        quiet: bool,
    ) -> bool {
        if next == *prev {
            return false;
        }
        let dir = if next > *prev { 1.0_f32 } else { -1.0_f32 };
        *prev = next;
        if quiet {
            spring.snap(next as f32);
            if let Some(s) = slide {
                s.snap(0.0);
            }
        } else {
            spring.to(next as f32, None, None);
            if let Some(s) = slide {
                s.snap(dir);
                s.to(0.0, None, None);
            }
        }
        true
    }

    pub(crate) fn tick(
        &mut self,
        dt: f32,
        motion_mode: MotionMode,
        expanded: &mut ExpandedRenderState,
    ) -> bool {
        let quiet = motion_mode == MotionMode::Quiet;
        let mut dirty = false;
        dirty |= Self::retarget(
            &mut self.prev_stock_subtab,
            expanded.m4.stock_subtab,
            &mut self.stock_subtab,
            Some(&mut self.stock_subtab_slide),
            quiet,
        );
        dirty |= Self::retarget(
            &mut self.prev_stock_market,
            expanded.m4.stock_market,
            &mut self.stock_market,
            None,
            quiet,
        );
        dirty |= Self::retarget(
            &mut self.prev_research_sec,
            expanded.m4.research_active_section,
            &mut self.research_sec,
            None,
            quiet,
        );
        let clash_idx = if expanded.m4.clash_mode.eq_ignore_ascii_case("global") {
            1
        } else if expanded.m4.clash_mode.eq_ignore_ascii_case("direct") {
            2
        } else {
            0
        };
        dirty |= Self::retarget(
            &mut self.prev_clash_mode_idx,
            clash_idx,
            &mut self.clash_mode,
            None,
            quiet,
        );
        let knowledge_filter_idx = ["全部", "图片", "文档", "文字", "音频", "视频", "回收站"]
            .iter()
            .position(|&f| f == expanded.knowledge_filter)
            .unwrap_or(0);
        dirty |= Self::retarget(
            &mut self.prev_knowledge_filter,
            knowledge_filter_idx,
            &mut self.knowledge_filter,
            Some(&mut self.knowledge_filter_slide),
            quiet,
        );
        for (spring, field) in [
            (&mut self.stock_subtab, &mut expanded.m4.stock_subtab_anim),
            (
                &mut self.stock_subtab_slide,
                &mut expanded.m4.stock_subtab_slide,
            ),
            (
                &mut self.knowledge_filter,
                &mut expanded.knowledge_filter_anim,
            ),
            (
                &mut self.knowledge_filter_slide,
                &mut expanded.knowledge_filter_slide,
            ),
            (&mut self.stock_market, &mut expanded.m4.stock_market_anim),
            (&mut self.research_sec, &mut expanded.m4.research_sec_anim),
            (&mut self.clash_mode, &mut expanded.m4.clash_mode_anim),
        ] {
            if spring.is_at_rest() {
                spring.snap(spring.target);
            } else {
                spring.step(dt);
            }
            if *field != spring.x && spring.x.is_finite() {
                *field = spring.x;
                dirty = true;
            }
        }
        let full = motion_mode == MotionMode::Full;
        expanded.m4.stock_subtab_velocity = if full { self.stock_subtab.v } else { 0. };
        expanded.knowledge_filter_velocity = if full { self.knowledge_filter.v } else { 0. };
        dirty
    }
}

pub(crate) struct AppState<'a> {
    pub(crate) t_start: Instant,
    pub(crate) config_path: PathBuf,
    pub(crate) config: Config,
    pub(crate) isl_cfg: wisland_core::config::IslandConfig,
    pub(crate) scale: f32,
    pub(crate) win_w: f32,
    pub(crate) win_h: f32,
    pub(crate) placement: Placement,
    pub(crate) window: &'a IslandWindow,
    pub(crate) renderer: LiquidGlassRenderer,
    pub(crate) composition: Option<crate::composition::Composition>,
    pub(crate) excluded: bool,
    pub(crate) has_initial_backdrop: bool,
    pub(crate) theme: ThemeState,
    pub(crate) compact: CompactRenderState,
    pub(crate) expanded: ExpandedRenderState,
    pub(crate) message_kinds: Vec<String>,
    pub(crate) body_preview: Vec<String>,
    pub(crate) launcher_icons_pending: bool,
    pub(crate) geom: IslandGeometry,
    pub(crate) hit_geom: Arc<Mutex<IslandGeometry>>,
    pub(crate) hotkeys: HotkeyManager,
    pub(crate) last_input_rgn: InputRegion,
    pub(crate) rt: tokio::runtime::Runtime,
    pub(crate) tx: mpsc::UnboundedSender<AsyncMsg>,
    pub(crate) rx: mpsc::UnboundedReceiver<AsyncMsg>,
    pub(crate) ctrl_tx: Option<std::sync::mpsc::Sender<ControlCommand>>,
    pub(crate) resources: crate::resources::IdleResources,
    pub(crate) clash_snapshot: ClashSnapshot,
    pub(crate) bilibili_bridge: tokio::task::JoinHandle<()>,
    pub(crate) bilibili_cache: Option<crate::bilibili_bridge::BilibiliPayload>,
    pub(crate) stocks_wake: Arc<PageWake>,
    pub(crate) stocks_worker: tokio::task::JoinHandle<()>,
    pub(crate) weather_cities: Vec<serde_json::Value>,
    pub(crate) weather_data: Vec<Option<WeatherPageView>>,
    pub(crate) weather_selected: usize,
    pub(crate) weather_pending_selection: Option<serde_json::Value>,
    pub(crate) weather_generation: u64,
    pub(crate) weather_worker: tokio::task::JoinHandle<()>,
    pub(crate) weather_wake: Arc<PageWake>,
    pub(crate) ledger_path: PathBuf,
    pub(crate) fund_code: String,
    pub(crate) portfolio: crate::investments::Portfolio,
    pub(crate) fund_request_id: u64,
    pub(crate) minute_request_id: u64,
    pub(crate) fund_quote: Option<PublishedNav>,
    pub(crate) simulation_request_id: u64,
    pub(crate) research_report: Option<String>,
    pub(crate) audio: AudioEndpoint,
    pub(crate) meter: Option<wisland_win32::audio::PeakMonitor>,
    pub(crate) lyrics_service: Option<Arc<LyricsService>>,
    pub(crate) lyrics_job: Option<tokio::task::JoinHandle<()>>,
    pub(crate) lyrics_track: Option<Arc<LyricsTrack>>,
    pub(crate) track_details: wisland_services::lyrics::TrackDetails,
    pub(crate) details_job: Option<tokio::task::JoinHandle<()>>,
    pub(crate) lyric_key: Option<TrackKey>,
    pub(crate) lyric_generation: u64,
    pub(crate) retry_lyrics: Instant,
    pub(crate) line_index: Option<usize>,
    pub(crate) media_tx: Arc<std::sync::mpsc::Sender<MediaCommand>>,
    pub(crate) playback_request: Option<home_state::PlaybackRequest>,
    pub(crate) timeline_visible: bool,
    pub(crate) sleeping: bool,
    pub(crate) media_worker: std::thread::JoinHandle<()>,
    pub(crate) activations: notifications::Activations,
    pub(crate) desktop_popups: Option<notifications::DesktopPopups>,
    pub(crate) notify_worker: tokio::task::JoinHandle<()>,
    pub(crate) controls_visible: bool,
    pub(crate) controls_since: Option<Instant>,
    pub(crate) clip_path: PathBuf,
    pub(crate) clip_max: usize,
    pub(crate) clip_store: Option<ClipboardStore>,
    pub(crate) knowledge_store: Option<KnowledgeStore>,
    pub(crate) knowledge_sync: tokio::task::JoinHandle<()>,
    pub(crate) capture_worker: Option<(
        std::sync::mpsc::Sender<CaptureRequest>,
        std::thread::JoinHandle<()>,
    )>,
    pub(crate) minimized_for_maximize: bool,
    pub(crate) compact_on_maximize: bool,
    pub(crate) compact_cycle: CompactCycleSchedule,
    pub(crate) media_auto_show: bool,
    pub(crate) hover_expand: bool,
    pub(crate) hide_fullscreen: bool,
    pub(crate) hover_expand_ms: u64,
    pub(crate) collapse_delay_ms: u64,
    pub(crate) blur_interval: Duration,
    pub(crate) running: bool,
    pub(crate) passthrough: bool,
    pub(crate) base_view: CompactViewMode,
    pub(crate) display_hz: u32,
    pub(crate) interaction_period: Duration,
    pub(crate) last_tick: Instant,
    pub(crate) previous_animation: bool,
    pub(crate) geometry_in_motion: bool,
    pub(crate) last_motion_frame: bool,
    pub(crate) last_capture: Instant,
    pub(crate) last_background_change: Instant,
    pub(crate) last_gpu_trim: Instant,
    pub(crate) needs_gpu_trim: bool,
    pub(crate) frames_since_trim: u64,
    pub(crate) last_service_poll: Instant,
    pub(crate) service_events: crate::service_events::ServiceEvents<'a>,
    pub(crate) last_blocker_scan: Option<Instant>,
    pub(crate) rotation_elapsed: Duration,
    pub(crate) last_sig: u64,
    pub(crate) last_clip_sequence: u32,
    pub(crate) last_vol_key: Option<(u32, bool)>,
    pub(crate) last_power: Option<wisland_win32::PowerStatus>,
    pub(crate) low_battery_notified: bool,
    pub(crate) last_caps_lock: bool,
    pub(crate) last_device_event: Option<Instant>,
    pub(crate) activity_until: Option<Instant>,
    pub(crate) volume_until: Option<Instant>,
    pub(crate) clipboard_copied_until: Option<Instant>,
    pub(crate) hover_enter_at: Option<Instant>,
    pub(crate) hover_leave_at: Option<Instant>,
    pub(crate) breath_color: wisland_core::theme::Rgba,
    pub(crate) breath_started: Option<Instant>,
    pub(crate) breath_until: Option<Instant>,
    pub(crate) dirty: bool,
    pub(crate) last_compact_size: (f32, f32),
    pub(crate) pointer_press: Option<PointerPress>,
    pub(crate) tab_drag: Option<TabDragState>,
    pub(crate) active_slider: Option<ActiveSlider>,
    pub(crate) last_brightness_edit: Option<Instant>,
    pub(crate) show_normal_compact: bool,
    pub(crate) fs_hidden: bool,
    pub(crate) backdrop_needs_refresh: bool,
    pub(crate) last_foreground_hwnd: isize,
    pub(crate) capturing: bool,
    pub(crate) media_app_id: String,
    pub(crate) settings_panel: Option<SettingsPanel>,
    pub(crate) settings_request: Option<&'static str>,
    pub(crate) last_settings_category: usize,
    pub(crate) settings_dark: bool,
    pub(crate) health_generation: u64,
    pub(crate) apply_previous: Option<Config>,
    pub(crate) weather_refresh: bool,
    pub(crate) weather_reset_cache: bool,
    pub(crate) weather_add_busy: bool,
    pub(crate) weather_status_until: Option<Instant>,
    pub(crate) previous_tab: PageKey,
    pub(crate) nav_spring: wisland_core::spring::Spring,
    pub(crate) secondary_springs: SecondarySprings,
    pub(crate) wheel_remainder: f32,
    pub(crate) stock_wheel_remainder: f32,
    pub(crate) market_wheel_remainder: f32,
    pub(crate) compact_switch_at: Option<Instant>,
    pub(crate) wheel_view: Option<(CompactViewMode, Instant)>,
    pub(crate) resume_until: Option<Instant>,
    pub(crate) flash_processes: BTreeMap<String, ToastApp>,
    pub(crate) last_flash_by_kind: BTreeMap<String, Instant>,
    pub(crate) notify_deduper: notifications::NotificationDeduper,
    pub(crate) pet: home_state::PetController,
    pub(crate) pomodoro: home_state::PomodoroTimer,
    pub(crate) monitor_sampler: wisland_win32::SystemMonitorSampler,
    pub(crate) monitor_active: bool,
    pub(crate) last_monitor_sample: Instant,
    pub(crate) download_watcher: Option<wisland_win32::DownloadWatcher>,
    pub(crate) activity_open_path: Option<PathBuf>,
    pub(crate) pending_update: Option<wisland_services::updater::UpdateInfo>,
    pub(crate) update_installing: bool,
    pub(crate) cover_hover: wisland_core::spring::Spring,
    pub(crate) media_timeline: home_state::MediaTimeline,
    pub(crate) profiler: crate::frame_render::ProfileSampler,
    pub(crate) plugins: crate::plugins::PluginManager,
}

impl AppState<'_> {
    pub(crate) fn trigger_breath(
        &mut self,
        color: wisland_core::theme::Rgba,
        duration: Duration,
        now: Instant,
    ) {
        self.breath_color = color;
        extend_breath_window(
            &mut self.breath_started,
            &mut self.breath_until,
            duration,
            now,
        );
    }

    fn cursor_inside_island(&self) -> bool {
        IslandWindow::cursor_position().is_some_and(|p| {
            self.geom.hit_test(PointF::new(
                p.x / self.placement.dpi,
                p.y / self.placement.dpi,
            ))
        })
    }

    pub(crate) fn apply_plugin_effects(
        &mut self,
        effects: crate::plugins::PluginEffects,
        now: Instant,
    ) {
        for (plugin_id, effect) in effects {
            match effect {
                wisland_sdk::PluginEffect::NotifyBanner {
                    title,
                    detail,
                    duration_ms,
                } => {
                    let glyph = self.plugins.glyph_for(plugin_id);
                    let accent = self.theme.palette().on;
                    self.compact.activity = Some(wisland_render::ActivityBanner {
                        glyph,
                        title,
                        sub: detail,
                        accent: Some(accent),
                        progress: None,
                    });
                    self.activity_until =
                        Some(now + Duration::from_millis(duration_ms.clamp(800, 15_000)));
                    self.trigger_breath(accent, Duration::from_millis(1600), now);
                    self.dirty = true;
                }
                wisland_sdk::PluginEffect::DesktopPopup { title, body } => {
                    if let Some(popups) = &mut self.desktop_popups {
                        popups.show(
                            &self.renderer,
                            wisland_render::PopupItem::new(plugin_id.to_owned(), title, body),
                            now,
                        );
                    }
                }
                wisland_sdk::PluginEffect::CopyToClipboard(text) => {
                    let _ = wisland_win32::write_clipboard_text(&text);
                }
                wisland_sdk::PluginEffect::OpenUrl(url) => {
                    if url.starts_with("https://") || url.starts_with("http://") {
                        let _ = wisland_win32::launch_app(&url);
                    }
                }
                wisland_sdk::PluginEffect::SaveConfig(value) => {
                    let key = format!("plugins.{plugin_id}");
                    self.config.set(&key, value);
                    let _ = self.config.save(&self.config_path);
                }
            }
        }
    }

    pub(crate) fn handle_plugin_event(
        &mut self,
        plugin_id: &'static str,
        event: wisland_sdk::PluginEvent,
        now: Instant,
    ) {
        let now_secs = now.duration_since(self.t_start).as_secs_f64();
        let is_active =
            self.geom.expanded && self.expanded.active_tab == PageKey::Plugin(plugin_id);
        let (changed, effects) =
            self.plugins
                .dispatch_event(plugin_id, event, now_secs, is_active, &self.config);
        self.apply_plugin_effects(effects, now);
        if changed {
            self.plugins.sync_active_view(&mut self.expanded);
            self.dirty = true;
        }
    }

    pub(crate) fn run(mut self) {
        while self.running {
            let now = Instant::now();
            if self.profiler.tick(
                now,
                self.t_start,
                self.compact.mode,
                self.geom.expanded,
                self.expanded.active_tab,
            ) {
                break;
            }
            // The time spent waiting on a static screen predates the input that
            // starts a new animation. Match the native display refresh step on wake.
            let wake_dt = (1.0 / self.display_hz as f32).min(1. / 60.);
            let dt = (now - self.last_tick).as_secs_f32().clamp(
                0.001,
                if self.previous_animation {
                    0.05
                } else {
                    wake_dt
                },
            );
            self.compact.anim_time_s = self.t_start.elapsed().as_secs_f32();

            let fresh_backdrop = self.drain_async_messages(now);
            self.handle_window_events(now);
            self.process_settings_and_weather(now);
            self.tick_and_render(now, dt, fresh_backdrop);
            self.last_tick = now;
        }
        self.shutdown();
    }

    fn tick_and_render(
        &mut self,
        now: Instant,
        dt: f32,
        fresh_backdrop: Option<wisland_win32::CapturedBackdrop>,
    ) {
        // Check for resume before skipping any work. Let the ordinary hide
        // transition settle the geometry, release controls and trim surfaces.
        let was_hidden = self.fs_hidden;
        if was_hidden {
            self.poll_os_services(now);
        }
        let sleep = self.can_sleep_hidden();
        if self.sleeping != sleep {
            self.sleeping = sleep;
            let _ = self.media_tx.send(MediaCommand::Background(sleep));
            if !sleep {
                self.backdrop_needs_refresh = true;
                self.dirty = true;
            }
        }
        if sleep {
            self.profiler.hidden_idle += 1;
            self.update_page_resources(now);
            self.release_idle_audio(now, false);
            // Stay interruptible by hotkeys, OS callbacks and notifications.
            IslandWindow::wait_for_input(125);
            return;
        }
        self.tick_tabs_and_springs(now, dt);
        let play_zone_hover = self.tick_pointer_and_hover(now);
        if !was_hidden {
            self.poll_os_services(now);
        }
        let (mini_active, animate_media, pet_active) =
            self.tick_compact_and_media(now, dt, play_zone_hover);
        self.render_and_pace_frame(
            now,
            dt,
            fresh_backdrop,
            mini_active,
            animate_media,
            pet_active,
        );
    }

    fn can_sleep_hidden(&self) -> bool {
        self.fs_hidden
            && self.geom.mode == IslandMode::Anchored
            && !self.geom.expanded
            && !self.previous_animation
            && !self.needs_gpu_trim
            && !self.capturing
            && self.pointer_press.is_none()
            && self.active_slider.is_none()
            && self.settings_panel.is_none()
            && !self.desktop_popups.as_ref().is_some_and(|p| p.has_windows())
            && !self.controls_visible
            && !self.stocks_wake.is_visible()
            && !self.weather_wake.is_visible()
            // Plugin ticks may have nonvisual effects. Keep their original cadence.
            && self.plugins.is_empty()
    }

    fn tick_tabs_and_springs(&mut self, now: Instant, dt: f32) {
        if self.expanded.active_tab != self.previous_tab {
            let prev = self.previous_tab;
            let next = self.expanded.active_tab;
            self.expanded.home.hover = None;
            self.expanded.home.pressed = None;
            self.expanded.clipboard_hover = None;
            self.expanded.m4.weather_hover = None;
            self.cover_hover.snap(0.);
            self.expanded.home.cover_hover = 0.;
            self.expanded.retarget_nav(prev, self.geom.w.x);
            self.previous_tab = next;
            if let PageKey::Plugin(old_id) = prev {
                self.handle_plugin_event(old_id, wisland_sdk::PluginEvent::Deactivate, now);
            }
            if let PageKey::Plugin(new_id) = next {
                self.handle_plugin_event(new_id, wisland_sdk::PluginEvent::Activate, now);
            }
            self.plugins.sync_active_view(&mut self.expanded);
            self.nav_spring
                .snap(if self.geom.motion_mode == MotionMode::Quiet {
                    1.0
                } else {
                    0.0
                });
            self.nav_spring.to(1.0, None, None);
            self.dirty = true;
        }
        {
            let active_plugin = if self.geom.expanded {
                match self.expanded.active_tab {
                    PageKey::Plugin(id) => Some(id),
                    _ => None,
                }
            } else {
                None
            };
            let now_secs = now.duration_since(self.t_start).as_secs_f64();
            let (plugin_dirty, plugin_effects) =
                self.plugins
                    .tick_all(now_secs, dt, active_plugin, &self.config);
            if !plugin_effects.is_empty() {
                self.apply_plugin_effects(plugin_effects, now);
            }
            if plugin_dirty {
                self.plugins.sync_active_view(&mut self.expanded);
                self.dirty = true;
            }
        }
        if self.nav_spring.is_at_rest() {
            self.nav_spring.snap(self.nav_spring.target);
        } else {
            self.nav_spring.step(dt);
        }
        let nav_val = self.nav_spring.x.clamp(-0.12, 1.12);
        if self.nav_spring.is_at_rest() {
            self.expanded.nav_origin = None;
        }
        self.expanded.nav_velocity = if self.geom.motion_mode == MotionMode::Full {
            self.nav_spring.v
        } else {
            0.
        };
        if self.expanded.nav_progress != nav_val && nav_val.is_finite() {
            self.expanded.nav_progress = nav_val;
            self.dirty = true;
        }

        // Secondary tab & pill springs (Stocks subtabs, A/HK/US market chips, Research sections, Clash modes)
        self.dirty |= self
            .secondary_springs
            .tick(dt, self.geom.motion_mode, &mut self.expanded);
    }

    fn tick_pointer_and_hover(&mut self, now: Instant) -> bool {
        // A queued mouse-up may trail the physical button. Allow it to arrive,
        // but never turn motion after release into a new drag or move a live drag.
        if let Some(ActiveSlider::MediaSeek { generation, .. }) = &self.active_slider
            && (*generation != self.lyric_generation
                || !self.expanded.home.can_seek
                || self.expanded.active_tab != PageKey::Home
                || !self.geom.expanded
                || self.fs_hidden)
        {
            self.active_slider = None;
            self.pointer_press = None;
            self.expanded.pointer_down = false;
            self.expanded.home.seek_preview = None;
            self.expanded.home.pressed = None;
            self.window.release_mouse_capture();
            self.dirty = true;
        }
        if let Some(press) = &mut self.pointer_press {
            let fg = IslandWindow::foreground_window();
            let held = press.is_held(IslandWindow::left_button_down(), fg);
            if held {
                press.at = now;
            }
            if fg != press.foreground
                || (!held && now.duration_since(press.at) > Duration::from_millis(1500))
            {
                if self.active_slider.take().is_some()
                    || press.captures_pointer()
                    || self.compact.play_pressed
                    || self.geom.mode == IslandMode::Dragging
                    || self.expanded.drag_tab.is_some()
                {
                    self.expanded.home.seek_preview = None;
                    self.window.release_mouse_capture();
                }
                if self.geom.mode == IslandMode::Dragging {
                    self.placement
                        .finish_drag(&mut self.geom, &mut self.config, &self.config_path);
                }
                if let Some(drag) = self.tab_drag.take()
                    && drag.active
                    && self.expanded.visible_tabs != drag.start_order
                {
                    save_tab_order(
                        &mut self.config,
                        &self.config_path,
                        &self.expanded.visible_tabs,
                    );
                }
                self.expanded.drag_tab = None;
                self.expanded.drag_tab_lift = 0.;
                self.expanded.pointer_down = false;
                self.expanded.home.pressed = None;
                self.compact.play_pressed = false;
                self.compact.pet_pressed = false;
                self.pointer_press = None;
                self.hover_enter_at = None;
                self.dirty = true;
            } else if held && let Some(screen) = IslandWindow::cursor_position() {
                let offset = press.offset;
                self.try_begin_island_drag(screen, fg);
                if self.geom.mode == IslandMode::Dragging {
                    self.dirty |= self.placement.drag_to(&mut self.geom, screen, offset);
                }
            }
        }

        // The button or pet face can sit under a stationary pointer without expanding.
        let play_zone_hover = if !self.geom.expanded
            && !(self.minimized_for_maximize && !self.show_normal_compact)
            && !self.passthrough
            && self.geom.mode == IslandMode::Anchored
            && let Some(p) = IslandWindow::cursor_position()
        {
            let (x, y) = self.window.screen_origin();
            let point = PointF::new(
                (p.x - x as f32) / self.placement.dpi,
                (p.y - y as f32) / self.placement.dpi,
            );
            let body = body_bounds(&self.placement.to_client(&self.geom));
            if self.compact.mode == CompactViewMode::Media {
                let in_zone = self.compact.in_play_zone(body, self.geom.edge, point);
                let over = self.compact.hit_play(body, self.geom.edge, point);
                self.dirty |= over != self.compact.play_hover;
                self.compact.play_hover = over;
                if in_zone || self.compact.play_pressed {
                    self.hover_enter_at = None;
                }
                in_zone
            } else {
                self.dirty |= std::mem::take(&mut self.compact.play_hover);
                if self.compact.in_pet_zone(body, self.geom.edge, point) || self.compact.pet_pressed
                {
                    self.hover_enter_at = None;
                }
                false
            }
        } else {
            self.compact.play_hover = false;
            false
        };
        // Apply debounced hover expand & collapse delays (eliminates border flicker).
        if let Some(t) = self.hover_enter_at
            && !self.geom.expanded
            && now.duration_since(t) >= Duration::from_millis(self.hover_expand_ms)
        {
            self.hover_enter_at = None;
            if !self.passthrough
                && !self.fs_hidden
                && self.pointer_press.is_none()
                && self.geom.mode == IslandMode::Anchored
                && !IslandWindow::left_button_down()
                && self.cursor_inside_island()
            {
                self.geom
                    .set_expanded(true, page_content_height(&self.expanded) * self.scale);
                self.dirty = true;
            }
        }
        if self.expanded.translate.editing
            && (!self.geom.expanded || self.expanded.active_tab != PageKey::Translate)
        {
            self.expanded.translate.editing = false;
            self.expanded.translate.select_all = false;
            self.expanded.translate.ime_preedit.clear();
            self.window.set_text_focus(false);
        }
        if self.expanded.knowledge_search_open
            && (!self.geom.expanded || self.expanded.active_tab != PageKey::Knowledge)
        {
            self.expanded.knowledge_search_open = false;
            self.expanded.knowledge_search_select_all = false;
            self.expanded.knowledge_ime_preedit.clear();
            self.window.set_text_focus(false);
        }
        if let Some(t) = self.hover_leave_at
            && self.geom.mode != IslandMode::Dragging
            && self.pointer_press.is_none()
            && !self.expanded.translate.editing
            && !self.expanded.knowledge_search_open
            && now.duration_since(t) >= Duration::from_millis(self.collapse_delay_ms)
        {
            self.hover_leave_at = None;
            // Resizing the viewport may deliver WM_MOUSELEAVE while still inside.
            if self.passthrough || !self.cursor_inside_island() {
                if self.geom.expanded {
                    self.expanded.hover_tab = None;
                    self.show_normal_compact = false;
                    self.geom
                        .set_expanded(false, page_content_height(&self.expanded) * self.scale);
                    self.dirty = true;
                } else if self.minimized_for_maximize && self.show_normal_compact {
                    self.show_normal_compact = false;
                    self.dirty = true;
                }
            }
        }

        // Brief 160ms dwell prevents fast wheel sweeps across Controls from
        // spawning PowerShell (brightness) or WinRT radio queries.
        let controls_active = if !self.fs_hidden
            && self.geom.expanded
            && self.expanded.active_tab == PageKey::Controls
        {
            now.duration_since(*self.controls_since.get_or_insert(now))
                >= Duration::from_millis(160)
        } else {
            self.controls_since = None;
            false
        };
        if controls_active != self.controls_visible {
            self.controls_visible = controls_active;
            self.send_control(ControlCommand::Visible(controls_active));
        }
        let stocks_active =
            !self.fs_hidden && self.geom.expanded && self.expanded.active_tab == PageKey::Stocks;
        self.stocks_wake.set_visible(stocks_active);
        self.tick_investments(stocks_active, now);
        self.update_page_resources(now);
        play_zone_hover
    }

    fn poll_os_services(&mut self, now: Instant) {
        let tick = now.duration_since(self.last_service_poll) >= Duration::from_millis(250);
        let (check_foreground, switched) =
            self.service_events
                .foreground_due(now, tick, &mut self.last_foreground_hwnd);
        self.backdrop_needs_refresh |= switched;
        // While hidden, never let a missing focus or geometry event delay
        // restoration beyond the original service tick.
        if check_foreground || (self.fs_hidden && tick) {
            self.profiler.foreground_checks += 1;
            self.refresh_foreground(now);
        }
        if !matches!(self.active_slider, Some(ActiveSlider::Volume(_)))
            && let Some(vol) = self.service_events.volume_update(now, tick, &self.audio)
        {
            self.profiler.volume_reads += 1;
            self.apply_system_volume(vol, now);
        }
        if self.service_events.clipboard_due(now, tick) {
            self.profiler.clipboard_checks += 1;
            self.update_clipboard_history(now);
        }
        if !tick {
            return;
        }
        self.last_service_poll = now;

        if self.service_events.clock_due() {
            let new_time = Local::now().format("%H:%M").to_string();
            if new_time != self.compact.time_text {
                self.compact.time_text = new_time;
                self.dirty = true;
            }
        }

        self.check_blockers(now);
        self.tick_periodic_services(now);
    }

    fn refresh_foreground(&mut self, now: Instant) {
        let hug = self
            .config
            .get_bool("island.hug_fullscreen")
            .unwrap_or(true);
        if self.expanded.msg_badge_count > 0 {
            let fg_exe = foreground_exe_name();
            if let Some(app) = self.flash_processes.get(&fg_exe)
                && clear_unread_kind(&mut self.expanded, &mut self.compact, &app.kind)
            {
                self.dirty = true;
            }
        }
        if self.fs_hidden
            || self.hide_fullscreen
            || self.compact_on_maximize
            || hug
            || self.isl_cfg.keep_on_top
        {
            let fg = query_foreground_state(self.window.hwnd());
            if self.hide_fullscreen {
                if fg.is_fullscreen && !self.fs_hidden {
                    self.fs_hidden = true;
                    self.hover_enter_at = None;
                    self.hover_leave_at = None;
                    if self.geom.expanded {
                        self.geom
                            .set_expanded(false, page_content_height(&self.expanded) * self.scale);
                    }
                    self.window.hide();
                    self.renderer.trim_unused_surfaces();
                } else if !fg.is_fullscreen && self.fs_hidden {
                    self.fs_hidden = false;
                    self.window.show();
                    self.backdrop_needs_refresh = true;
                    self.dirty = true;
                }
            } else if self.fs_hidden {
                self.fs_hidden = false;
                self.window.show();
                self.dirty = true;
            }
            if self.isl_cfg.keep_on_top {
                self.window.maintain_topmost(fg, now);
            }
            if !fg.is_own_process {
                let maximized = self.compact_on_maximize && !fg.is_fullscreen && fg.is_maximized;
                if maximized != self.minimized_for_maximize {
                    self.minimized_for_maximize = maximized;
                    self.show_normal_compact = false;
                    self.hover_enter_at = None;
                    if maximized && self.isl_cfg.expand_mode != "always" && self.geom.expanded {
                        self.geom
                            .set_expanded(false, page_content_height(&self.expanded) * self.scale);
                    }
                    self.dirty = true;
                }
            }
            if self.geom.mode == IslandMode::Anchored
                && let Some(bounds) = self
                    .window
                    .display_bounds(hug && !self.hide_fullscreen && fg.is_fullscreen)
            {
                self.dirty |= self.placement.update_work_area(
                    bounds,
                    &mut self.geom,
                    self.config.get_f64("island.pos").unwrap_or(0.5) as f32,
                );
            }
        }
    }

    fn check_blockers(&mut self, now: Instant) {
        if !self.fs_hidden
            && !self.geom.expanded
            && self.pointer_press.is_none()
            && self.hover_enter_at.is_none()
            && self.geom.mode == IslandMode::Anchored
            && self.geom.w.is_at_rest()
            && self.geom.h.is_at_rest()
            && self
                .last_blocker_scan
                .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(1))
            && self
                .config
                .get_bool("island.avoid_other_islands")
                .unwrap_or(true)
        {
            self.last_blocker_scan = Some(now);
            self.dirty |= self.placement.adjust_for_blockers(
                self.window,
                &mut self.geom,
                self.config.get_f64("island.pos").unwrap_or(0.5) as f32,
                true,
            );
        }
    }

    fn apply_system_volume(&mut self, vol: wisland_win32::AudioStatus, now: Instant) {
        self.expanded.volume_pct = (vol.volume * 100.0).round() as u32;
        if self.expanded.home.muted != vol.muted || self.expanded.m4.volume_muted != vol.muted {
            self.expanded.home.muted = vol.muted;
            self.expanded.m4.volume_muted = vol.muted;
            self.dirty = true;
        }
        let key = (self.expanded.volume_pct, vol.muted);
        if self.last_vol_key.is_some_and(|prev| prev != key) {
            self.compact.volume = vol.volume;
            self.compact.muted = vol.muted;
            self.volume_until = Some(now + Duration::from_millis(1800));
            self.dirty = true;
        }
        self.last_vol_key = Some(key);
    }

    fn tick_periodic_services(&mut self, now: Instant) {
        if let Some(was_break) = self.pomodoro.tick(now) {
            self.pet.surprise(now);
            let col = if was_break {
                wisland_core::theme::Rgba::rgb(0xff9f0a)
            } else {
                wisland_core::theme::Rgba::rgb(0x30d158)
            };
            self.trigger_breath(col, Duration::from_millis(3600), now);
            self.compact.activity = Some(wisland_render::ActivityBanner {
                glyph: wisland_core::theme::Glyphs::CHECK,
                title: if was_break {
                    "休息结束"
                } else {
                    "专注完成"
                }
                .into(),
                sub: if was_break {
                    "准备开始吧"
                } else {
                    "休息一下吧"
                }
                .into(),
                accent: Some(col),
                progress: None,
            });
            self.activity_until = Some(now + Duration::from_secs(5));
            self.dirty = true;
        }
        let timer_view = self.pomodoro.view();
        if timer_view != self.compact.timer {
            self.compact.timer = timer_view.clone();
            self.expanded.home.timer = timer_view;
            self.dirty = true;
        }

        let caps_now = wisland_win32::caps_lock_on();
        if caps_now != self.last_caps_lock {
            self.last_caps_lock = caps_now;
            if self
                .config
                .get_bool("system.hardware_capsules")
                .unwrap_or(true)
            {
                self.compact.activity = Some(wisland_render::ActivityBanner {
                    glyph: if caps_now {
                        wisland_core::theme::Glyphs::CHECK
                    } else {
                        wisland_core::theme::Glyphs::BOLT
                    },
                    title: "大写锁定".into(),
                    sub: if caps_now {
                        "已开启".into()
                    } else {
                        "已关闭".into()
                    },
                    accent: Some(if caps_now {
                        self.theme.palette().on
                    } else {
                        self.theme.palette().text
                    }),
                    progress: None,
                });
                self.activity_open_path = None;
                self.activity_until = Some(now + Duration::from_millis(1800));
                self.dirty = true;
            }
        }

        // Zero-plugin Downloads watcher updates (event-driven background thread, 0% CPU when idle).
        if let Some(snap) = self
            .download_watcher
            .as_ref()
            .and_then(|w| w.drain_latest())
        {
            let next_dl = snap.active.map(|dl| {
                let speed = wisland_win32::format_speed_compact(dl.speed_bps);
                let size = wisland_win32::format_bytes_short(dl.downloaded_bytes);
                let label = if dl.active_count > 1 {
                    format!("{} (+{})", dl.display_name, dl.active_count - 1)
                } else {
                    dl.display_name
                };
                self.expanded.m4.download_name = label.clone();
                self.expanded.m4.download_meta = format!("{size} · {speed}/s");
                wisland_render::CompactDownloadView {
                    name: label,
                    speed_text: speed,
                    size_text: size,
                    count: dl.active_count,
                }
            });
            if next_dl.is_none() && !self.expanded.m4.download_name.is_empty() {
                self.expanded.m4.download_name.clear();
                self.expanded.m4.download_meta.clear();
                self.dirty = true;
            }
            if next_dl != self.compact.download {
                self.compact.download = next_dl;
                self.dirty = true;
            }
            if let Some(done) = snap.completed {
                let green = wisland_core::theme::Rgba::rgb(0x30d158);
                self.trigger_breath(green, Duration::from_millis(3200), now);
                self.compact.activity = Some(wisland_render::ActivityBanner {
                    glyph: wisland_core::theme::Glyphs::CHECK,
                    title: "下载完成 · 点击打开".into(),
                    sub: format!(
                        "{} ({})",
                        done.filename,
                        wisland_win32::format_bytes_short(done.size_bytes)
                    ),
                    accent: Some(green),
                    progress: None,
                });
                self.activity_open_path = Some(done.folder);
                self.activity_until = Some(now + Duration::from_millis(5500));
                self.dirty = true;
            }
        }

        // On-demand lightweight System Monitor (1s cadence ONLY when Monitor view or Controls tab is visible).
        let compact_is_mini = self.minimized_for_maximize && !self.show_normal_compact;
        let want_monitor = !self.fs_hidden
            && ((self.geom.expanded && self.expanded.active_tab == PageKey::Controls)
                || (!self.geom.expanded
                    && !compact_is_mini
                    && self.compact.mode == CompactViewMode::Monitor));
        if want_monitor {
            if !self.monitor_active
                || now.duration_since(self.last_monitor_sample) >= Duration::from_secs(1)
            {
                let snap = self.monitor_sampler.sample();
                let down = wisland_win32::format_speed_compact(snap.net_down_bps);
                let up = wisland_win32::format_speed_compact(snap.net_up_bps);
                let cpu_pct = snap.cpu_percent.round().clamp(0.0, 100.0) as u8;
                let ram_pct = snap.ram_percent.round().clamp(0.0, 100.0) as u8;
                self.compact.monitor = wisland_render::CompactMonitorView {
                    down_text: format!("↓{down}"),
                    up_text: format!("↑{up}"),
                    cpu_pct,
                    ram_pct,
                };
                self.expanded.m4.sys_cpu_pct = cpu_pct;
                self.expanded.m4.sys_ram_pct = ram_pct;
                self.expanded.m4.sys_ram_text =
                    format!("{:.1}/{:.0}G", snap.ram_used_gb, snap.ram_total_gb);
                self.expanded.m4.sys_down_text = format!("{down}/s");
                self.expanded.m4.sys_up_text = format!("{up}/s");
                self.monitor_active = true;
                self.last_monitor_sample = now;
                self.dirty = true;
            }
        } else if self.monitor_active {
            self.monitor_sampler.reset();
            self.monitor_active = false;
        }
    }

    fn update_clipboard_history(&mut self, now: Instant) {
        let Some(store) = &mut self.clip_store else {
            return;
        };
        if clipboard_sequence() == self.last_clip_sequence {
            return;
        }
        let Some((sequence, content)) = read_history_item(16 * 1024 * 1024) else {
            self.service_events.clipboard_busy(now);
            return;
        };
        self.last_clip_sequence = sequence;
        let changed = match content {
            HistoryContent::Image(extension, bytes) => store
                .push_image(&self.clip_path, extension, &bytes, self.clip_max)
                .inspect_err(|error| warn!(%error, "could not save clipboard image"))
                .unwrap_or(false),
            HistoryContent::Text(text) => store.push_text(&text, self.clip_max),
            HistoryContent::Skip => false,
        };
        if changed {
            if let Err(error) = store.save(&self.clip_path) {
                warn!(%error, "could not save clipboard history");
            }
            sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
            self.dirty = true;
        }
    }

    fn tick_compact_and_media(
        &mut self,
        now: Instant,
        dt: f32,
        play_zone_hover: bool,
    ) -> (bool, bool, bool) {
        if self.wheel_view.is_some_and(|(_, until)| now >= until) {
            self.wheel_view = None;
            self.dirty = true;
        }

        if self
            .clipboard_copied_until
            .is_some_and(|until| now >= until)
        {
            self.clipboard_copied_until = None;
            if self.expanded.clipboard_copied_id.take().is_some() {
                self.dirty = true;
            }
        }
        if let (Some(t0), Some(t1)) = (self.breath_started, self.breath_until) {
            if now >= t1 {
                self.breath_started = None;
                self.breath_until = None;
                self.geom.breath_alpha.snap(0.0);
                self.dirty = true;
            } else {
                let elapsed = now.duration_since(t0).as_secs_f32();
                let remain = t1.duration_since(now).as_secs_f32();
                let env = wisland_core::spring::smooth(elapsed / 0.45)
                    * wisland_core::spring::smooth(remain / 1.1);
                let wave = 0.5 - 0.5 * (elapsed * std::f32::consts::TAU * 0.5).cos();
                let k = env * (0.26 + 0.74 * wave);
                self.geom.breath_alpha.snap(k);
                self.dirty = true;
            }
        } else if self.geom.breath_alpha.x > 0.001 {
            self.geom.breath_alpha.snap(0.0);
            self.dirty = true;
        }
        let resolved_mode = if self.volume_until.is_some_and(|t| now < t) {
            CompactViewMode::Volume
        } else if self.activity_until.is_some_and(|t| now < t) {
            CompactViewMode::Activity
        } else {
            self.activity_open_path = None;
            if let Some((temporary, _)) = self.wheel_view {
                temporary
            } else if self.media_auto_show
                && (self.compact.media_playing
                    || (self.compact.mode == CompactViewMode::Media
                        && (play_zone_hover
                            || self.compact.play_hover
                            || self.compact.play_pressed
                            || self.resume_until.is_some_and(|until| now < until))))
                && !self.compact.media_title.is_empty()
            {
                CompactViewMode::Media
            } else {
                // Charge only time actually spent showing a page, never time behind
                // media, notifications, a full-screen app, or the expanded panel.
                if !self.geom.expanded
                    && !self.fs_hidden
                    && (!self.minimized_for_maximize || self.show_normal_compact)
                    && self.geom.mode == IslandMode::Anchored
                    && self.pointer_press.is_none()
                    && self.compact.mode == self.base_view
                    && self.compact_cycle.advance(
                        &mut self.base_view,
                        &mut self.rotation_elapsed,
                        now.duration_since(self.last_tick)
                            .min(Duration::from_secs(1)),
                    )
                {
                    if self.geom.motion_mode != MotionMode::Quiet {
                        self.compact.switch_from = Some(self.compact.mode);
                        self.compact.switch_direction = -1.;
                        self.compact_switch_at = Some(now);
                    }
                    self.dirty = true;
                }
                self.base_view
            }
        };
        if let Some(start) = self.compact_switch_at {
            let elapsed = now.duration_since(start).as_secs_f32();
            self.compact.switch_progress = wisland_core::spring::smooth(elapsed / 0.26);
            if elapsed >= 0.26 || self.geom.expanded {
                self.compact.switch_from = None;
                self.compact_switch_at = None;
            }
            self.dirty = true;
        }
        let live_pos = self.media_timeline.current_position(now);
        let progress_changed = self.expanded.home.position != live_pos;
        if progress_changed {
            self.expanded.home.position = live_pos;
        }
        if !self.cover_hover.is_at_rest() {
            self.cover_hover.step(dt);
            self.expanded.home.cover_hover = self.cover_hover.x.clamp(0.0, 1.0);
            self.dirty |= self.geom.expanded && self.expanded.active_tab == PageKey::Home;
        }

        let lyric_position = live_pos.map(|pos| pos + 0.15);
        let line = lyric_position.and_then(|pos| self.lyrics_track.as_ref()?.line_at(pos));
        let index = line.map(|(i, _)| i);
        self.compact.lyric_timing = index.and_then(|i| {
            let track = self.lyrics_track.as_ref()?;
            let start = track.lines.get(i)?.time_s;
            let end = track
                .lines
                .get(i + 1)
                .map_or(self.media_timeline.duration(), |next| next.time_s);
            let duration = if end > start {
                (end - start).min(10.0)
            } else {
                5.0
            };
            Some(((lyric_position? - start).max(0.0) as f32, duration as f32))
        });
        let lyric_changed = self.line_index != index
            || (self.compact.media_label.is_empty() && !self.compact.media_title.is_empty());
        if lyric_changed {
            self.line_index = index;
            self.compact.lyric_line = line
                .map(|(_, s)| s)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            self.compact.previous_label = std::mem::take(&mut self.compact.media_label);
            self.compact.media_label = self.compact.lyric_line.clone().unwrap_or_else(|| {
                if self.compact.media_artist.is_empty() {
                    self.compact.media_title.clone()
                } else {
                    format!(
                        "{}  ·  {}",
                        self.compact.media_title, self.compact.media_artist
                    )
                }
            });
            self.compact.label_width = self.renderer.measure_media_text(&self.compact.media_label);
            self.compact.label_since = self.compact.anim_time_s;
        }
        self.compact.quiet = self.geom.motion_mode == MotionMode::Quiet;
        let mode_changed = resolved_mode != self.compact.mode;
        self.compact.mode = resolved_mode;
        let mini_active = self.minimized_for_maximize
            && !self.show_normal_compact
            && self.geom.mode == IslandMode::Anchored
            && !self.geom.expanded
            && resolved_mode != CompactViewMode::Activity
            && resolved_mode != CompactViewMode::Volume;
        self.weather_wake.set_visible(
            !self.fs_hidden
                && ((self.geom.expanded && self.expanded.active_tab == PageKey::Weather)
                    || (!self.geom.expanded
                        && !mini_active
                        && resolved_mode == CompactViewMode::Clock)),
        );
        let (cw, ch) = if mini_active {
            if self.geom.edge.is_horizontal() {
                (MINI_LENGTH, MINI_DEPTH)
            } else {
                (MINI_DEPTH, MINI_LENGTH)
            }
        } else {
            self.compact.size_hint_for_edge(self.geom.edge)
        };
        if self.last_compact_size != (cw, ch)
            && !self.compact.play_pressed
            && !self.compact.play_hover
            && !play_zone_hover
        {
            self.last_compact_size = (cw, ch);
            self.geom.set_compact_size(cw * self.scale, ch * self.scale);
        }
        if self.geom.expanded {
            let want_h = page_content_height(&self.expanded) * self.scale;
            let want_total =
                want_h + wisland_core::state::NAV_H + wisland_core::state::PAD * 2.0 + 6.0;
            if (self.geom.h.target - want_total).abs() > 1.0 {
                self.geom.set_expanded(true, want_h);
            }
        }
        self.dirty |= lyric_changed || mode_changed;

        let animate_media = !self.fs_hidden
            && !mini_active
            && ((!self.geom.expanded
                && matches!(
                    self.compact.mode,
                    CompactViewMode::Media | CompactViewMode::Pet
                ))
                || (self.geom.expanded && self.expanded.active_tab == PageKey::Home));
        // Always keep timeline active while media is playing so KuGou duration,
        // progress bar, and synced lyrics are immediately ready in every mode.
        let need_timeline = self.compact.media_playing
            || (animate_media
                && (self.geom.expanded || self.compact.mode == CompactViewMode::Media));
        if self.timeline_visible != need_timeline {
            self.timeline_visible = need_timeline;
            let _ = self.media_tx.send(MediaCommand::Timeline(need_timeline));
        }
        let need_peak = self.compact.media_playing && animate_media;
        self.release_idle_audio(now, need_peak);
        let peak_now = if need_peak {
            let p = self
                .meter
                .get_or_insert_with(wisland_win32::audio::PeakMonitor::start)
                .sample();
            self.compact.audio_peak = self.compact.audio_peak * 0.6 + p * 0.4;
            self.compact.audio_peak
        } else {
            self.compact.audio_peak *= 0.85;
            0.0
        };
        self.compact.advance_bars(dt);
        self.geom.music_wave = (animate_media
            && !self.geom.expanded
            && self.compact.mode == CompactViewMode::Media
            && self.compact.media_playing)
            .then_some((music_wave_level(peak_now), self.compact.anim_time_s));
        if mini_active && self.geom.motion_mode != MotionMode::Quiet {
            self.dirty = true;
        }
        if self.compact.mode == CompactViewMode::Media
            && !mini_active
            && !self.geom.expanded
            && (self.compact.media_playing
                || (!self.compact.quiet
                    && (self.compact.anim_time_s - self.compact.label_since < 0.33
                        || (self.geom.edge.is_horizontal()
                            && self.compact.label_width > cw - 120.))))
        {
            self.dirty = true;
        }
        let pet_active = !self.fs_hidden
            && !mini_active
            && ((self.geom.expanded && self.expanded.active_tab == PageKey::Home)
                || (!self.geom.expanded && self.compact.mode == CompactViewMode::Pet));
        if pet_active {
            let local_geom = self.placement.to_client(&self.geom);
            let bb = body_bounds(&local_geom);
            let (origin_x, origin_y) = self.window.screen_origin();
            let cursor_local = IslandWindow::cursor_position().map(|pt| {
                PointF::new(
                    (pt.x - origin_x as f32) / self.placement.dpi,
                    (pt.y - origin_y as f32) / self.placement.dpi,
                )
            });
            let (pet_center, pet_rect, padding) = if self.geom.expanded {
                let zones = layout_expanded_hit_zones(bb, &self.expanded);
                let rect = zones.home.map(|h| h.pet).unwrap_or(bb);
                (rect.center(), rect, 24.)
            } else {
                (self.compact.pet_center(bb, self.geom.edge), bb, 40.)
            };
            let (look_px, near) = if let Some(cur) = cursor_local {
                let expanded_rect = RectF {
                    x: pet_rect.x - padding,
                    y: pet_rect.y - padding,
                    w: pet_rect.w + padding * 2.,
                    h: pet_rect.h + padding * 2.,
                };
                (
                    PointF::new(cur.x - pet_center.x, cur.y - pet_center.y),
                    HomeLayout::contains(expanded_rect, cur),
                )
            } else {
                (PointF::new(0.0, 0.0), false)
            };
            let mut face = self.pet.step(
                now,
                dt,
                home_state::PetInput {
                    look_px,
                    near,
                    pressed: self.compact.pet_pressed
                        || self.expanded.home.pressed == Some(wisland_render::HomeTarget::Pet),
                    compact: !self.geom.expanded,
                    quiet: self.geom.motion_mode == MotionMode::Quiet,
                    audio_peak: peak_now,
                },
            );
            if self.pomodoro.is_focus_running() && face.mood == wisland_render::PetMood::Idle {
                face.mood = wisland_render::PetMood::Squint;
                face.expression = 0.65;
            }
            let pet_changed = face.visibly_differs(self.compact.pet);
            if pet_changed {
                self.expanded.home.pet = face;
                self.compact.pet = face;
            }
            self.dirty |= pet_needs_redraw(
                pet_changed,
                progress_changed,
                self.geom.expanded,
                self.compact.quiet,
            );
        }

        (mini_active, animate_media, pet_active)
    }

    fn shutdown(mut self) {
        self.hotkeys.unregister_all(self.window.hwnd());
        self.bilibili_bridge.abort();
        self.stocks_worker.abort();
        self.weather_worker.abort();
        self.knowledge_sync.abort();
        self.notify_worker.abort();
        if let Some(job) = self.lyrics_job.take() {
            job.abort();
        }
        if let Some(job) = self.details_job.take() {
            job.abort();
        }
        drop(self.ctrl_tx.take());
        drop(self.media_tx);
        // An OS media session can stop responding while ending. It does not own persistent data.
        drop(self.media_worker);
        if let Some((sender, worker)) = self.capture_worker {
            drop(sender);
            let _ = worker.join();
        }
    }
}

fn extend_breath_window(
    started: &mut Option<Instant>,
    until: &mut Option<Instant>,
    duration: Duration,
    now: Instant,
) {
    let target = now + duration;
    let active = started.is_some() && until.is_some_and(|prev| now < prev);
    if !active {
        *started = Some(now);
    }
    *until = Some(until.map_or(target, |prev| prev.max(target)));
}

#[cfg(test)]
mod breath_tests {
    use super::*;

    #[test]
    fn consecutive_notifications_extend_duration_without_resetting_phase() {
        let t0 = Instant::now();
        let mut started = None;
        let mut until = None;

        extend_breath_window(&mut started, &mut until, Duration::from_millis(3600), t0);
        assert_eq!(started, Some(t0));
        assert_eq!(until, Some(t0 + Duration::from_millis(3600)));

        let t1 = t0 + Duration::from_millis(1200);
        extend_breath_window(&mut started, &mut until, Duration::from_millis(3600), t1);
        assert_eq!(
            started,
            Some(t0),
            "phase origin must remain intact while active"
        );
        assert_eq!(until, Some(t1 + Duration::from_millis(3600)));

        let t2 = t1 + Duration::from_millis(4000);
        extend_breath_window(&mut started, &mut until, Duration::from_millis(3600), t2);
        assert_eq!(
            started,
            Some(t2),
            "new cycle starts fresh after previous ended"
        );
    }
}
