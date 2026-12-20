use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use chrono::Local;
use tokio::sync::mpsc;
use tracing::warn;
use wisland_core::config::Config;
use wisland_core::shape::{PointF, RectF};
use wisland_core::state::{
    EXP_W, IslandGeometry, IslandMode, MINI_DEPTH, MINI_LENGTH, WIN_H, WIN_W,
};
use wisland_core::theme::{MotionMode, ThemeState};
use wisland_knowledge::KnowledgeStore;
use wisland_render::{
    CompactRenderState, CompactViewMode, ExpandedRenderState, GlassFrame,
    HomeLayout, LiquidGlassRenderer, PageKey, WeatherPageView, layout_expanded_hit_zones,
};
use wisland_services::fund_workflows::PublishedNav;
use wisland_services::lyrics::{LyricsService, LyricsTrack, TrackKey};
use wisland_win32::{AudioEndpoint, ClashSnapshot, ClipboardStore, HotkeyManager, IslandWindow, ToastApp, clipboard_sequence, foreground_exe_name, query_foreground_state, read_clipboard_image, read_clipboard_text};
use crate::backdrop;
use crate::config_sync::{
    activation_task, body_bounds, breath_band_px, clear_unread_kind,
    InputRegion, save_tab_order, sync_clipboard_views, viewport_size,
};
use crate::home_state;
use crate::input::{PointerPress, TabDragState, page_content_height};
use crate::knowledge_capture::CaptureRequest;
use crate::notifications;
use crate::placement::Placement;
use crate::settings_panel::SettingsPanel;
use crate::workers::{AsyncMsg, ControlCommand, MediaCommand, PageWake};

// Keep the playing contour visible on quiet outputs and devices without a
// usable meter. The volume controls and equalizer still use the real signal.
fn music_wave_level(peak: f32) -> f32 {
    0.30 + 0.37 * peak.max(0.0).sqrt()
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
            let lookup_key = if mode == CompactViewMode::Media { "music" } else { key.as_str() };
            let seconds = durations
                .and_then(|map| {
                    map.get(lookup_key)
                        .or_else(|| (mode == CompactViewMode::Media).then(|| map.get("media")).flatten())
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

    cfg.set("island.compact_cycle_items", serde_json::json!(["pet", "monitor"]));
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
fn accepts_pointer(geom: &IslandGeometry, point: PointF) -> bool {
    let rect = geom.body_rect();
    let dx = (point.x - rect.center().x).abs() - rect.w * 0.5;
    let dy = (point.y - rect.center().y).abs() - rect.h * 0.5;
    (dx <= 4. && dy <= 4.) || geom.hit_test(point)
}

fn compact_pressure(geom: &IslandGeometry, cursor: Option<PointF>, pressed: bool) -> f32 {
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
    assert_eq!(compact_pressure(&geom, Some(PointF::new(center.x, 50.)), false), 0.);
    geom.poke.snap(1.);
    assert_eq!(compact_pressure(&geom, Some(center), false), hover);
    geom.begin_drag();
    assert_eq!(geom.poke.x, 0.);
}

#[test]
fn only_the_visible_contour_blocks_clicks_to_other_apps() {
    use wisland_core::shape::Edge;
    let bounds = RectF { x: 0., y: 0., w: 900., h: 680. };
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        let (w, h) = if edge.is_horizontal() { (160., 36.) } else { (50., 100.) };
        let geom = IslandGeometry::new(bounds, edge, 0.5, w, h);
        let body = crate::config_sync::body_bounds(&geom);
        let c = body.center();
        assert!(accepts_pointer(&geom, c), "{edge:?}");
        // Inside the old padded rectangle, but clearly outside the glass.
        let (outside, near) = if edge.is_horizontal() {
            (PointF::new(body.x + body.w + 16., c.y), PointF::new(body.x + body.w + 3., c.y))
        } else {
            (PointF::new(c.x, body.y + body.h + 16.), PointF::new(c.x, body.y + body.h + 3.))
        };
        assert!(!accepts_pointer(&geom, outside), "{edge:?}");
        assert!(accepts_pointer(&geom, near), "{edge:?} keeps a small grab margin");
    }
}

pub(crate) enum ActiveSlider {
    MediaSeek { track: RectF, generation: u64 },
    Volume(RectF),
    Brightness(RectF),
    Plugin {
        plugin_id: &'static str,
        slider_id: String,
        track: RectF,
    },
}

pub(crate) struct AppState<'a> {
    pub(crate) t_start: Instant,
    pub(crate) profile_time: Option<Duration>,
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
    pub(crate) capture_worker: Option<(std::sync::mpsc::Sender<CaptureRequest>, std::thread::JoinHandle<()>)>,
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
    pub(crate) prev_stock_subtab: usize,
    pub(crate) stock_subtab_spring: wisland_core::spring::Spring,
    pub(crate) stock_subtab_slide_spring: wisland_core::spring::Spring,
    pub(crate) prev_knowledge_filter: usize,
    pub(crate) knowledge_filter_spring: wisland_core::spring::Spring,
    pub(crate) knowledge_filter_slide_spring: wisland_core::spring::Spring,
    pub(crate) prev_stock_market: usize,
    pub(crate) stock_market_spring: wisland_core::spring::Spring,
    pub(crate) prev_research_sec: usize,
    pub(crate) research_sec_spring: wisland_core::spring::Spring,
    pub(crate) prev_clash_mode_idx: usize,
    pub(crate) clash_mode_spring: wisland_core::spring::Spring,
    pub(crate) wheel_remainder: f32,
    pub(crate) stock_wheel_remainder: f32,
    pub(crate) market_wheel_remainder: f32,
    pub(crate) compact_switch_at: Option<Instant>,
    pub(crate) wheel_view: Option<(CompactViewMode, Instant)>,
    pub(crate) resume_until: Option<Instant>,
    pub(crate) flash_processes: BTreeMap<String, ToastApp>,
    pub(crate) last_flash_by_kind: BTreeMap<String, Instant>,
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
    pub(crate) sample_at: Instant,
    pub(crate) sample_cpu: Option<wisland_win32::window::ProcessUsage>,
    pub(crate) loops: u64,
    pub(crate) frames: u64,
    pub(crate) captures: u64,
    pub(crate) plugins: crate::plugins::PluginManager,
}

impl AppState<'_> {
    pub(crate) fn apply_plugin_effects(
        &mut self,
        effects: Vec<(&'static str, wisland_sdk::PluginEffect)>,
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
                    self.breath_color = accent;
                    self.breath_started = Some(now);
                    self.breath_until = Some(now + Duration::from_millis(1600));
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
        let is_active = self.geom.expanded && self.expanded.active_tab == PageKey::Plugin(plugin_id);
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
    if let Some(limit) = self.profile_time {
        let elapsed = now.duration_since(self.sample_at);
        let finished = now.duration_since(self.t_start) >= limit;
        if elapsed >= Duration::from_secs(1) || finished {
            if let Some(usage) = wisland_win32::window::process_usage() {
                let cpu = self.sample_cpu.map_or(0., |last| {
                    (usage.cpu_seconds - last.cpu_seconds) * 1000.
                        / elapsed.as_secs_f64().max(0.001)
                });
                let (loops, frames, captures) = (self.loops, self.frames, self.captures);
                println!(
                    "PROFILE t={:.2} ws_mib={:.2} private_ws_mib={:.2} commit_mib={:.2} cpu_ms_s={cpu:.2} loops={loops} frames={frames} captures={captures} mode={:?} expanded={} tab={:?}",
                    self.t_start.elapsed().as_secs_f64(),
                    usage.working_set,
                    usage.private_working_set,
                    usage.private_commit,
                    self.compact.mode,
                    self.geom.expanded, self.expanded.active_tab,
                );
                self.sample_cpu = Some(usage);
            }
            self.sample_at = now;
            (self.loops, self.frames, self.captures) = (0, 0, 0);
        }
        if finished {
            break;
        }
        self.loops += 1;
    }
    // The time spent waiting on a static screen predates the input that
    // starts a new animation. Match the native display refresh step on wake.
    let wake_dt = (1.0 / self.display_hz as f32).min(1. / 60.);
    let dt = (now - self.last_tick)
        .as_secs_f32()
        .clamp(0.001, if self.previous_animation { 0.05 } else { wake_dt });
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
        self.nav_spring.snap(if self.geom.motion_mode == MotionMode::Quiet {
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
    let quiet_motion = self.geom.motion_mode == MotionMode::Quiet;
    if self.expanded.m4.stock_subtab != self.prev_stock_subtab {
        let dir = if self.expanded.m4.stock_subtab > self.prev_stock_subtab {
            1.0_f32
        } else {
            -1.0_f32
        };
        self.prev_stock_subtab = self.expanded.m4.stock_subtab;
        if quiet_motion {
            self.stock_subtab_spring.snap(self.prev_stock_subtab as f32);
            self.stock_subtab_slide_spring.snap(0.0);
        } else {
            self.stock_subtab_spring.to(self.prev_stock_subtab as f32, None, None);
            self.stock_subtab_slide_spring.snap(dir);
            self.stock_subtab_slide_spring.to(0.0, None, None);
        }
        self.dirty = true;
    }
    if self.expanded.m4.stock_market != self.prev_stock_market {
        self.prev_stock_market = self.expanded.m4.stock_market;
        if quiet_motion {
            self.stock_market_spring.snap(self.prev_stock_market as f32);
        } else {
            self.stock_market_spring.to(self.prev_stock_market as f32, None, None);
        }
        self.dirty = true;
    }
    if self.expanded.m4.research_active_section != self.prev_research_sec {
        self.prev_research_sec = self.expanded.m4.research_active_section;
        if quiet_motion {
            self.research_sec_spring.snap(self.prev_research_sec as f32);
        } else {
            self.research_sec_spring.to(self.prev_research_sec as f32, None, None);
        }
        self.dirty = true;
    }
    let clash_idx = if self.expanded.m4.clash_mode.eq_ignore_ascii_case("global") {
        1
    } else if self.expanded.m4.clash_mode.eq_ignore_ascii_case("direct") {
        2
    } else {
        0
    };
    if clash_idx != self.prev_clash_mode_idx {
        self.prev_clash_mode_idx = clash_idx;
        if quiet_motion {
            self.clash_mode_spring.snap(clash_idx as f32);
        } else {
            self.clash_mode_spring.to(clash_idx as f32, None, None);
        }
        self.dirty = true;
    }
    let knowledge_filter_idx = ["全部", "图片", "文档", "文字", "音频", "视频", "回收站"]
        .iter()
        .position(|&f| f == self.expanded.knowledge_filter)
        .unwrap_or(0);
    if knowledge_filter_idx != self.prev_knowledge_filter {
        let dir = if knowledge_filter_idx > self.prev_knowledge_filter {
            1.0_f32
        } else {
            -1.0_f32
        };
        self.prev_knowledge_filter = knowledge_filter_idx;
        if quiet_motion {
            self.knowledge_filter_spring
                .snap(knowledge_filter_idx as f32);
            self.knowledge_filter_slide_spring.snap(0.0);
        } else {
            self.knowledge_filter_spring
                .to(knowledge_filter_idx as f32, None, None);
            self.knowledge_filter_slide_spring.snap(dir);
            self.knowledge_filter_slide_spring.to(0.0, None, None);
        }
        self.dirty = true;
    }
    for (spring, field) in [
        (&mut self.stock_subtab_spring, &mut self.expanded.m4.stock_subtab_anim),
        (
            &mut self.stock_subtab_slide_spring,
            &mut self.expanded.m4.stock_subtab_slide,
        ),
        (
            &mut self.knowledge_filter_spring,
            &mut self.expanded.knowledge_filter_anim,
        ),
        (
            &mut self.knowledge_filter_slide_spring,
            &mut self.expanded.knowledge_filter_slide,
        ),
        (&mut self.stock_market_spring, &mut self.expanded.m4.stock_market_anim),
        (&mut self.research_sec_spring, &mut self.expanded.m4.research_sec_anim),
        (&mut self.clash_mode_spring, &mut self.expanded.m4.clash_mode_anim),
    ] {
        if spring.is_at_rest() {
            spring.snap(spring.target);
        } else {
            spring.step(dt);
        }
        if *field != spring.x && spring.x.is_finite() {
            *field = spring.x;
            self.dirty = true;
        }
    }

    self.expanded.m4.stock_subtab_velocity = if self.geom.motion_mode == MotionMode::Full {
        self.stock_subtab_spring.v
    } else {
        0.
    };
    self.expanded.knowledge_filter_velocity = if self.geom.motion_mode == MotionMode::Full {
        self.knowledge_filter_spring.v
    } else {
        0.
    };

    // A queued mouse-up may trail the physical button. Allow it to arrive,
    // but never turn motion after release into a new drag or move a live drag.
    if let Some(ActiveSlider::MediaSeek { generation, .. }) = &self.active_slider
        && (*generation != self.lyric_generation || !self.expanded.home.can_seek
            || self.expanded.active_tab != PageKey::Home || !self.geom.expanded || self.fs_hidden)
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
        if fg != press.foreground || (!held && now.duration_since(press.at) > Duration::from_millis(1500)) {
            if self.active_slider.take().is_some() || !self.geom.expanded || self.compact.play_pressed
                || self.geom.mode == IslandMode::Dragging || self.expanded.drag_tab.is_some()
            {
                self.expanded.home.seek_preview = None;
                self.window.release_mouse_capture();
            }
            if self.geom.mode == IslandMode::Dragging {
                self.placement.finish_drag(&mut self.geom, &mut self.config, &self.config_path);
            }
            if let Some(drag) = self.tab_drag.take() && drag.active && self.expanded.visible_tabs != drag.start_order {
                save_tab_order(&mut self.config, &self.config_path, &self.expanded.visible_tabs);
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
            if self.geom.mode != IslandMode::Dragging && press.can_start_drag(screen, held) {
                self.window.set_mouse_capture();
                self.geom.begin_drag();
                self.compact.pet_pressed = false;
                self.hover_enter_at = None;
                self.hover_leave_at = None;
                self.dirty = true;
            }
            if self.geom.mode == IslandMode::Dragging {
                self.dirty |= self.placement.drag_to(&mut self.geom, screen, press.offset);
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
            if self.compact.in_pet_zone(body, self.geom.edge, point) || self.compact.pet_pressed {
                self.hover_enter_at = None;
            }
            false
        }
    } else {
        self.compact.play_hover = false;
        false
    };
    // Apply debounced hover expand & collapse delays (eliminates border flicker).
    if let Some(t) = self.hover_enter_at {
        if !self.geom.expanded && now.duration_since(t) >= Duration::from_millis(self.hover_expand_ms) {
            self.hover_enter_at = None;
            if !self.passthrough && !self.fs_hidden && self.pointer_press.is_none()
                && self.geom.mode == IslandMode::Anchored
                && IslandWindow::cursor_position().is_some_and(|p| {
                    self.geom.hit_test(PointF::new(p.x / self.placement.dpi, p.y / self.placement.dpi))
                })
            {
                self.geom.set_expanded(true, page_content_height(&self.expanded) * self.scale);
                self.dirty = true;
            }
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
    if let Some(t) = self.hover_leave_at {
        if self.geom.mode != IslandMode::Dragging
            && self.pointer_press.is_none()
            && !self.expanded.translate.editing
            && !self.expanded.knowledge_search_open
            && now.duration_since(t) >= Duration::from_millis(self.collapse_delay_ms)
        {
            self.hover_leave_at = None;
            // A viewport change may generate WM_MOUSELEAVE even when the
            // cursor never left the island. Check the current contour.
            let still_inside = !self.passthrough && IslandWindow::cursor_position().is_some_and(|p| {
                self.geom.hit_test(PointF::new(p.x / self.placement.dpi, p.y / self.placement.dpi))
            });
            if still_inside {
                // Cursor is still inside the island; let the next real WM_MOUSELEAVE collapse it.
            } else if self.geom.expanded {
                self.expanded.hover_tab = None;
                self.show_normal_compact = false;
                self.geom.set_expanded(false, page_content_height(&self.expanded) * self.scale);
                self.dirty = true;
            } else if self.minimized_for_maximize && self.show_normal_compact {
                self.show_normal_compact = false;
                self.dirty = true;
            }
        }
    }

    // Brief 160ms dwell prevents fast wheel sweeps across Controls from
    // spawning PowerShell (brightness) or WinRT radio queries.
    let controls_active = if !self.fs_hidden && self.geom.expanded && self.expanded.active_tab == PageKey::Controls {
        now.duration_since(*self.controls_since.get_or_insert(now)) >= Duration::from_millis(160)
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
    self.update_page_resources(now);

    // Periodic OS service polling (~4 Hz).
    if now.duration_since(self.last_service_poll) >= Duration::from_millis(250) {
        self.last_service_poll = now;

        let new_time = Local::now().format("%H:%M").to_string();
        if new_time != self.compact.time_text {
            self.compact.time_text = new_time;
            self.dirty = true;
        }

        let hug = self.config.get_bool("island.hug_fullscreen").unwrap_or(true);
        if self.expanded.msg_badge_count > 0 {
            let fg_exe = foreground_exe_name();
            if let Some(app) = self.flash_processes.get(&fg_exe)
                && clear_unread_kind(&mut self.expanded, &mut self.compact, &app.kind)
            {
                self.dirty = true;
            }
        }
        if self.hide_fullscreen || self.compact_on_maximize || hug || self.isl_cfg.keep_on_top {
            let fg = query_foreground_state(self.window.hwnd());
            if self.hide_fullscreen {
                if fg.is_fullscreen && !self.fs_hidden {
                    self.fs_hidden = true;
                    self.hover_enter_at = None;
                    self.hover_leave_at = None;
                    if self.geom.expanded {
                        self.geom.set_expanded(false, page_content_height(&self.expanded) * self.scale);
                    }
                    self.window.hide();
                    self.renderer.trim_unused_surfaces();
                } else if !fg.is_fullscreen && self.fs_hidden {
                    self.fs_hidden = false;
                    self.window.show();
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
                        self.geom.set_expanded(false, page_content_height(&self.expanded) * self.scale);
                    }
                    self.dirty = true;
                }
            }
            if self.geom.mode == IslandMode::Anchored
                && let Some(bounds) =
                    self.window.display_bounds(hug && !self.hide_fullscreen && fg.is_fullscreen)
            {
                self.dirty |= self.placement.update_work_area(
                    bounds, &mut self.geom, self.config.get_f64("island.pos").unwrap_or(0.5) as f32,
                );
            }
        }
        if !self.fs_hidden
            && !self.geom.expanded
            && self.pointer_press.is_none()
            && self.hover_enter_at.is_none()
            && self.geom.mode == IslandMode::Anchored
            && self.geom.w.is_at_rest() && self.geom.h.is_at_rest()
            && self.last_blocker_scan
                .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(1))
            && self.config
                .get_bool("island.avoid_other_islands")
                .unwrap_or(true)
        {
            self.last_blocker_scan = Some(now);
            self.dirty |= self.placement.adjust_for_blockers(
                &self.window,
                &mut self.geom,
                self.config.get_f64("island.pos").unwrap_or(0.5) as f32,
                true,
            );
        }

        if !matches!(self.active_slider, Some(ActiveSlider::Volume(_)))
            && let Some(vol) = self.audio.volume_status()
        {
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

        if let Some(was_break) = self.pomodoro.tick(now) {
            self.pet.surprise(now);
            let col = if was_break {
                wisland_core::theme::Rgba::rgb(0xff9f0a)
            } else {
                wisland_core::theme::Rgba::rgb(0x30d158)
            };
            self.breath_color = col;
            self.breath_until = Some(now + Duration::from_millis(3600));
            self.geom.breath_alpha.to(1.0, None, None);
            self.compact.activity = Some(wisland_render::ActivityBanner {
                glyph: wisland_core::theme::Glyphs::CHECK,
                title: if was_break { "休息结束" } else { "专注完成" }.into(),
                sub: if was_break { "准备开始吧" } else { "休息一下吧" }.into(),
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
            if self.config.get_bool("system.hardware_capsules").unwrap_or(true) {
                self.compact.activity = Some(wisland_render::ActivityBanner {
                    glyph: if caps_now {
                        wisland_core::theme::Glyphs::CHECK
                    } else {
                        wisland_core::theme::Glyphs::BOLT
                    },
                    title: "大写锁定".into(),
                    sub: if caps_now { "已开启".into() } else { "已关闭".into() },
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
        if let Some(snap) = self.download_watcher.as_ref().and_then(|w| w.drain_latest()) {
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
                self.breath_color = green;
                self.breath_started = Some(now);
                self.breath_until = Some(now + Duration::from_millis(3200));
                self.geom.breath_alpha.to(1.0, None, None);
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
            if !self.monitor_active || now.duration_since(self.last_monitor_sample) >= Duration::from_secs(1) {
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

        let sequence = clipboard_sequence();
        if sequence != self.last_clip_sequence {
            self.last_clip_sequence = sequence;
            if let Some(store) = &mut self.clip_store {
                let changed = if let Some((extension, bytes)) =
                    read_clipboard_image(16 * 1024 * 1024)
                {
                    store
                        .push_image(&self.clip_path, extension, &bytes, self.clip_max)
                        .inspect_err(|error| warn!(%error, "could not save clipboard image"))
                        .unwrap_or(false)
                } else {
                    read_clipboard_text().is_some_and(|text| store.push_text(&text, self.clip_max))
                };
                if changed {
                    if let Err(error) = store.save(&self.clip_path) {
                        warn!(%error, "could not save clipboard history");
                    }
                    sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
                    self.dirty = true;
                }
            }
        }
    }

    if self.wheel_view.is_some_and(|(_, until)| now >= until) {
        self.wheel_view = None;
        self.dirty = true;
    }

    if self.clipboard_copied_until.is_some_and(|until| now >= until) {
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
            if !self.geom.expanded && !self.fs_hidden
                && (!self.minimized_for_maximize || self.show_normal_compact)
                && self.geom.mode == IslandMode::Anchored && self.pointer_press.is_none()
                && self.compact.mode == self.base_view
                && self.compact_cycle.advance(
                    &mut self.base_view,
                    &mut self.rotation_elapsed,
                    now.duration_since(self.last_tick).min(Duration::from_secs(1)),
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
        let end = track.lines.get(i + 1)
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
                format!("{}  ·  {}", self.compact.media_title, self.compact.media_artist)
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
    self.weather_wake.set_visible(!self.fs_hidden && (
        (self.geom.expanded && self.expanded.active_tab == PageKey::Weather)
        || (!self.geom.expanded && !mini_active && resolved_mode == CompactViewMode::Clock)
    ));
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
            && matches!(self.compact.mode, CompactViewMode::Media | CompactViewMode::Pet))
            || (self.geom.expanded && self.expanded.active_tab == PageKey::Home));
    // Always keep timeline active while media is playing so KuGou duration,
    // progress bar, and synced lyrics are immediately ready in every mode.
    let need_timeline = self.compact.media_playing
        || (animate_media && (self.geom.expanded || self.compact.mode == CompactViewMode::Media));
    if self.timeline_visible != need_timeline {
        self.timeline_visible = need_timeline;
        let _ = self.media_tx.send(MediaCommand::Timeline(need_timeline));
    }
    let need_peak = self.compact.media_playing && animate_media;
    self.release_idle_audio(now, need_peak);
    let peak_now = if need_peak {
        let p = self.meter.get_or_insert_with(wisland_win32::audio::PeakMonitor::start).sample();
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
                    || (self.geom.edge.is_horizontal() && self.compact.label_width > cw - 120.))))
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
        let mut face = self.pet.step(now, dt, home_state::PetInput {
            look_px,
            near,
            pressed: self.compact.pet_pressed
                || self.expanded.home.pressed == Some(wisland_render::HomeTarget::Pet),
            compact: !self.geom.expanded,
            quiet: quiet_motion,
            audio_peak: peak_now,
        });
        if self.pomodoro.is_focus_running() && face.mood == wisland_render::PetMood::Idle {
            face.mood = wisland_render::PetMood::Squint;
            face.expression = 0.65;
        }
        let pet_changed = face.visibly_differs(self.compact.pet);
        if pet_changed {
            self.expanded.home.pet = face;
            self.compact.pet = face;
        }
        self.dirty |= pet_changed || progress_changed;
    }

    let popups_animating = self.desktop_popups.as_mut().is_some_and(|popups| {
        popups.update(self.theme.palette(), now, |kind| {
            self.activations.request(&self.rt, &self.tx, kind, false, now, activation_task(&self.config, kind));
        })
    });
    if self.settings_dark != self.theme.palette().dark {
        self.settings_dark = self.theme.palette().dark;
        wisland_win32::set_popup_theme_dark(self.settings_dark);
        if let Some(panel) = self.settings_panel.as_mut() {
            panel.invalidate();
        }
    }
    if let Some(panel) = self.settings_panel.as_mut() {
        panel.render(self.theme.palette());
    }
    let fg_now = IslandWindow::foreground_window();
    if fg_now != self.last_foreground_hwnd {
        self.last_foreground_hwnd = fg_now;
        self.backdrop_needs_refresh = true;
    }
    let cursor = IslandWindow::cursor_position()
        .map(|p| PointF::new(p.x / self.placement.dpi, p.y / self.placement.dpi));
    let pressure = if mini_active || self.fs_hidden || self.geom.expanded
        || self.geom.mode != IslandMode::Anchored
    {
        0.
    } else {
        compact_pressure(&self.geom, cursor, self.pointer_press.is_some())
    };
    if pressure > 0. && let Some(point) = self.pointer_press.as_ref()
        .map(|press| PointF::new(press.screen.x / press.dpi, press.screen.y / press.dpi))
        .or(cursor)
    {
        self.geom.poke_at(point, pressure);
    } else {
        self.geom.poke_to(0.);
    }
    let previous_mode = self.geom.mode;
    let animating = self.geom.step(dt);
    self.window.set_click_through(
        self.geom.mode == IslandMode::Snapping && self.pointer_press.is_none()
            && cursor.is_some_and(|p| !accepts_pointer(&self.geom, p)),
    );
    let final_geometry_frame = self.geometry_in_motion && !animating;
    self.geometry_in_motion = animating;
    self.previous_animation = animating || !self.nav_spring.is_at_rest() || !self.cover_hover.is_at_rest()
        || !self.stock_subtab_spring.is_at_rest() || !self.stock_market_spring.is_at_rest()
        || !self.knowledge_filter_spring.is_at_rest() || !self.knowledge_filter_slide_spring.is_at_rest()
        || !self.research_sec_spring.is_at_rest() || !self.clash_mode_spring.is_at_rest()
        || self.compact_switch_at.is_some() || pet_active || (animate_media && self.compact.media_playing);
    // Only the software backend resizes the HWND. GPU content is cropped
    // independently, preserving placement, hit testing and backdrop coordinates.
    if let Some(surface) = &mut self.composition {
        self.dirty |= surface.policy.update(now, self.geom.mode, self.geom.expanded, animating);
    }
    let viewport = if !self.renderer.is_layered() || self.geom.mode != IslandMode::Anchored {
        (WIN_W * self.scale, WIN_H * self.scale)
    } else {
        let small = viewport_size(self.geom.edge, self.scale, false);
        if self.geom.expanded || (animating && (self.win_w > small.0 || self.win_h > small.1)) {
            viewport_size(self.geom.edge, self.scale, true)
        } else {
            small
        }
    };
    let center = PointF::new(self.geom.cx.x, self.geom.cy.x);
    let resized = !self.fs_hidden
        && viewport != (self.win_w, self.win_h)
        && self.placement.resize_window(&self.window, center, viewport);
    if resized {
        (self.win_w, self.win_h) = viewport;
        self.dirty = true;
    }
    let motion_frame = animating || self.geom.mode != IslandMode::Anchored
        || !self.nav_spring.is_at_rest() || self.tab_drag.as_ref().is_some_and(|d| d.active)
        || !self.stock_subtab_spring.is_at_rest() || !self.stock_market_spring.is_at_rest()
        || !self.knowledge_filter_spring.is_at_rest() || !self.knowledge_filter_slide_spring.is_at_rest()
        || !self.research_sec_spring.is_at_rest() || !self.clash_mode_spring.is_at_rest();
    if motion_frame {
        self.needs_gpu_trim = true;
        self.last_gpu_trim = now;
    } else if (self.needs_gpu_trim && now.duration_since(self.last_gpu_trim) >= Duration::from_secs(4))
        || (self.frames_since_trim >= 450 && now.duration_since(self.last_gpu_trim) >= Duration::from_secs(15))
    {
        self.needs_gpu_trim = false;
        self.frames_since_trim = 0;
        self.last_gpu_trim = now;
        self.renderer.trim_idle_driver_memory();
    }
    // Wait for a valid capture so switching devices doesn't flash an empty
    // background. Do not keep a second copy of the pixels between iterations.
    let mut replacement = None;
    if let Some(bd) = &fresh_backdrop
        && let Some(surface) = &mut self.composition
        && !self.fs_hidden && !resized
        && (!self.geom.expanded || self.isl_cfg.expand_mode == "always")
        && self.pointer_press.is_none() && self.hover_enter_at.is_none()
        && self.hover_leave_at.is_none() && self.settings_panel.is_none()
        && !self.desktop_popups.as_ref().is_some_and(|p| p.has_windows())
        && surface.adapter.take_if_ready(now, !motion_frame && !self.last_motion_frame)
    {
        match self.renderer.replacement_for_auto(&self.isl_cfg.font_family) {
            Ok(Some(mut next)) => {
                next.upload_preblurred_backdrop(
                    bd.width, bd.height, &bd.rgba, self.window.dpi_scale(),
                );
                replacement = Some(next);
                self.dirty = true;
            }
            Ok(None) => {}
            Err(error) => warn!(%error, "keeping current display adapter"),
        }
    }
    let redraw = !self.fs_hidden && (animating || self.dirty || previous_mode != self.geom.mode
        || final_geometry_frame || self.last_motion_frame != motion_frame);
    if redraw {
        let moved = !resized && self.placement.position_window(&self.window, center, self.win_w, self.win_h);
        if moved || resized {
            self.backdrop_needs_refresh = true;
            self.last_sig = 0;
            if self.renderer.is_layered() {
                let (pw, ph) = self.window.physical_size();
                self.renderer.resize(pw, ph, self.window.dpi_scale());
            }
        }
    }
    // Moving between displays with the same DPI doesn't send WM_DPICHANGED.
    if previous_mode == IslandMode::Snapping && self.geom.mode == IslandMode::Anchored {
        self.refresh_display_timing();
    }
    // Never start a capture for the previous location after resize or drag.
    let capture_interval = if now.duration_since(self.last_background_change) > Duration::from_secs(2) {
        // A foreground switch, drag or resize bypasses the idle delay.
        let since_change = now.duration_since(self.last_background_change);
        let idle_ms = if !self.geom.expanded && since_change > Duration::from_secs(30) {
            2500
        } else if since_change > Duration::from_secs(6) {
            1250
        } else {
            500
        };
        self.blur_interval.max(Duration::from_millis(idle_ms))
    } else if self.geom.expanded {
        self.blur_interval.max(Duration::from_millis(350))
    } else if mini_active {
        self.blur_interval.max(Duration::from_millis(500))
    } else {
        self.blur_interval.max(Duration::from_millis(250))
    };
    // A moving viewport invalidates the result before the capture worker
    // returns. Keep the last texture until the new position and shape settle.
    if final_geometry_frame || (self.last_motion_frame && !motion_frame) {
        self.backdrop_needs_refresh = true;
    }
    if !self.fs_hidden
        && !self.capturing
        && !motion_frame
        && (self.backdrop_needs_refresh || now.duration_since(self.last_capture) >= capture_interval)
    {
        self.backdrop_needs_refresh = false;
        self.last_capture = now;
        self.captures += 1;
        self.capturing = true;
        let view = backdrop::Viewport {
            hwnd: self.window.hwnd(),
            origin: self.window.screen_origin(),
            size: self.window.physical_size(),
            excluded: self.excluded,
            edge: self.geom.edge,
        };
        let body = body_bounds(&self.placement.to_client(&self.geom));
        let dpi = self.window.dpi_scale();
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || {
            let _ = tx.send(AsyncMsg::Backdrop(view, view.read(body, dpi)));
        });
    }
    if redraw {
        let local = self.placement.to_client(&self.geom);
        if let Ok(mut guard) = self.hit_geom.lock() {
            *guard = local.clone();
        }
        let paths = local.build_paths();
        let bb = body_bounds(&local);
        let (len, dep) = if self.geom.edge.is_horizontal() {
            (bb.w, bb.h)
        } else {
            (bb.h, bb.w)
        };
        let mini_blend = if self.minimized_for_maximize && self.geom.mode == IslandMode::Anchored {
            wisland_core::spring::smooth(
                1.0 - ((len - MINI_LENGTH * self.scale).abs() / (16.0 * self.scale))
                    .max((dep - MINI_DEPTH * self.scale).abs() / (8.0 * self.scale)),
            )
        } else {
            0.0
        };
        let (cw, _) = self.compact.size_hint_for_edge(self.geom.edge);
        let exp_t =
            ((self.geom.w.x - cw * self.scale) / ((EXP_W - cw).max(1.0) * self.scale)).clamp(0.0, 1.0);
        let compact_alpha = (1.0 - exp_t * 2.5).clamp(0.0, 1.0) * (1.0 - mini_blend);
        let expanded_alpha = ((exp_t - 0.55) / 0.45).clamp(0.0, 1.0);

        self.last_input_rgn.sync(
            self.window, &local, &paths, self.renderer.is_layered(), animating,
        );
        let frame = GlassFrame {
            viewport_logical: (self.win_w, self.win_h),
            dpi_scale: self.window.dpi_scale(),
            body_rect: bb,
            paths: &paths,
            palette: self.isl_cfg.island_palette(self.theme.palette()),
            edge: self.geom.edge,
            breath_color: self.breath_color,
            breath_alpha: self.geom.breath_alpha.x,
            breath_band_px: breath_band_px(&self.geom),
            use_backdrop: self.has_initial_backdrop,
            compact: if compact_alpha > 0.01 || mini_blend > 0.01 {
                Some(&self.compact)
            } else {
                None
            },
            compact_alpha,
            mini_blend,
            expanded: if expanded_alpha > 0.01 {
                Some(&self.expanded)
            } else {
                None
            },
            expanded_alpha,
        };
        self.frames += 1;
        self.frames_since_trim = self.frames_since_trim.saturating_add(1);
        self.last_motion_frame = motion_frame;
        let result = if let Some(surface) = &self.composition {
            let size = self.window.physical_size();
            if let Some(mut next) = replacement {
                match surface.render(&mut next, &frame, size, self.scale) {
                    Ok(()) => {
                        tracing::info!(from = self.renderer.adapter_name(), to = next.adapter_name(),
                            "switched display adapter");
                        self.renderer = next;
                        self.launcher_icons_pending = true;
                        self.resources.launcher_generation += 1;
                        Ok(())
                    }
                    Err(error) => {
                        warn!(%error, "adapter switch failed, keeping previous renderer");
                        self.renderer.invalidate_composition_binding();
                        surface.render(&mut self.renderer, &frame, size, self.scale)
                    }
                }
            } else {
                surface.render(&mut self.renderer, &frame, size, self.scale)
            }
        } else {
            self.renderer.render_update(&frame, motion_frame, None)
        };
        if let Err(err) = result {
            warn!(%err, "render_frame error");
            self.dirty = true;
        } else {
            self.dirty = false;
        }
        // Prioritize gestures and springs. Steady animations use elapsed time.
        let interactive = animating
            || popups_animating
            || self.pointer_press.is_some()
            || self.compact_switch_at.is_some()
            || !self.nav_spring.is_at_rest()
            || !self.stock_subtab_spring.is_at_rest()
            || !self.knowledge_filter_spring.is_at_rest()
            || !self.knowledge_filter_slide_spring.is_at_rest()
            || !self.stock_market_spring.is_at_rest()
            || !self.research_sec_spring.is_at_rest()
            || !self.clash_mode_spring.is_at_rest()
            || !self.cover_hover.is_at_rest()
            || self.active_slider.is_some();
        // GPU swap chains already block to hardware VSync in Present(1).
        // Never follow Present(1) with std::thread::sleep (15.6 ms Windows
        // timer granularity halves frame rate and introduces spring jitter).
        let elapsed = now.elapsed();
        if self.renderer.is_layered() {
            let period = if interactive {
                self.interaction_period
            } else if mini_active {
                let speed = (self.compact.anim_time_s * 2.).cos().abs();
                Duration::from_millis((62. - 30. * speed) as u64)
            } else if self.geom.expanded {
                Duration::from_secs_f64(1. / 30.)
            } else {
                Duration::from_secs_f64(1. / 60.)
            };
            let wait = period.saturating_sub(elapsed);
            if !wait.is_zero() {
                IslandWindow::wait_for_input(wait.as_millis().max(1) as u32);
            }
        } else if interactive {
            if elapsed < Duration::from_millis(2) {
                IslandWindow::wait_for_input(4);
            }
        } else if mini_active {
            let speed = (self.compact.anim_time_s * 2.).cos().abs();
            let period = Duration::from_millis((62. - 30. * speed) as u64);
            let wait = period.saturating_sub(elapsed);
            if !wait.is_zero() {
                IslandWindow::wait_for_input(wait.as_millis().max(1) as u32);
            }
        } else {
            // Pace steady ambient animations (media visualizer, lyrics scroll, pet)
            // to ~40 Hz; wait_for_input wakes immediately on any mouse/keyboard
            // event so interactive gestures stay at full native display refresh.
            let wait = Duration::from_millis(24).saturating_sub(elapsed);
            if !wait.is_zero() {
                IslandWindow::wait_for_input(wait.as_millis().max(1) as u32);
            }
        }
    } else if popups_animating {
        std::thread::sleep(Duration::from_millis(8));
    } else {
        let wait = if self.hover_enter_at.is_some()
            || self.hover_leave_at.is_some()
            || self.pointer_press.is_some()
        {
            16
        } else if self.fs_hidden {
            125
        } else if pet_active {
            24
        } else if self.capturing
            || self.geom.expanded
            || self.desktop_popups.as_ref().is_some_and(|p| p.has_windows())
        {
            40
        } else {
            85
        };
        IslandWindow::wait_for_input(wait);
    }
    }

    fn shutdown(mut self) {
        self.hotkeys.unregister_all(self.window.hwnd());
        self.bilibili_bridge.abort();
        self.stocks_worker.abort();
        self.weather_worker.abort();
        self.knowledge_sync.abort();
        self.notify_worker.abort();
        drop(self.media_tx);
        // An OS media session can stop responding while ending. It does not own persistent data.
        drop(self.media_worker);
        if let Some((sender, worker)) = self.capture_worker {
            drop(sender);
            let _ = worker.join();
        }
    }
}
