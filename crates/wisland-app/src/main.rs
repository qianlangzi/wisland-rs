#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backdrop;
mod funds;
mod home_state;
mod knowledge_capture;
mod notifications;
mod placement;
mod research;
mod settings_input;
mod settings_panel;
mod stock_alerts;
mod translation;
mod weather_ui;

use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use knowledge_capture::{CaptureRequest, Material, run_capture_worker, sync_queue};
use placement::Placement;
use settings_panel::{PanelAction, SettingsPanel};
use tokio::sync::mpsc;
use tracing::{info, warn};
use wisland_core::config::Config;
use wisland_core::shape::{Edge, PointF, RectF};
use wisland_core::state::{
    BREATH_BAND, EXP_W, IslandGeometry, IslandMode, MINI_DEPTH, MINI_LENGTH, NAV_H, PAD, WIN_H,
    WIN_W,
};
use wisland_core::theme::{
    Glyphs, MotionMode, ThemeMode, ThemeState, kind_color, kind_light_color,
};
use wisland_knowledge::{KnowledgeStore, TaskState};
use wisland_render::{
    ActivityBanner, CardTone, ClipboardCardView, ClipboardTarget, CompactRenderState,
    CompactViewMode, ControlAction, ExpandedRenderState, FundWatchView, GlassFrame, GpuPreference,
    HomeLayout, HomeTarget, KnowledgeCardView, LiquidGlassRenderer, MessageHistoryRow, PageKey,
    StockRowView, StocksAction, WeatherAction, WeatherPageView, layout_expanded_hit_zones,
    stock_market_key,
};
use wisland_services::fund_workflows::{
    PublishedNav, resolve_and_fetch_nav, simulate, valid_code,
};
use wisland_services::translate::TranslateService;
use wisland_services::{
    lyrics::{LyricsService, LyricsTrack, TrackKey},
    stocks::{StockService, normalize_stock_code},
};
use wisland_win32::tray::{
    CMD_EXIT, CMD_SETTINGS, CMD_THEME_AUTO, CMD_THEME_DARK, CMD_THEME_LIGHT, CMD_THEME_ROUGE,
    CMD_THEME_SKY, CMD_TOGGLE_EXPAND, CMD_TOGGLE_PASSTHROUGH,
};
use wisland_win32::{
    AudioEndpoint, ClashClient, ClashSnapshot, ClipboardStore, DirectCompositionHost,
    HotkeyManager, IslandInstance, IslandWindow, MediaController, MouseButton, NotificationItem,
    RadioState, ToastApp, TrayIcon, TrayMenuItem, WinEvent, WpnDbPoller, attach_parent_console,
    clipboard_sequence, cursor_in_system_tray, enable_per_monitor_dpi, exe_name_of_hwnd,
    expand_env_vars, foreground_exe_name, is_shell_flash_candidate, launch_app, open_or_focus_app,
    pick_open_file, process_working_set_mb, prompt_text, query_brightness, query_foreground_state,
    query_radios, read_clipboard_files, read_clipboard_image, read_clipboard_text,
    scan_notify_popups, set_bluetooth_enabled, set_brightness, set_wifi_enabled, view_text,
    write_clipboard_text, write_sysproxy,
};

const HOTKEY_TOGGLE_ID: i32 = 1;
const HOTKEY_CLIPBOARD_ID: i32 = 2;
const HOTKEY_TRANSLATE_ID: i32 = 3;
const HOTKEY_KNOWLEDGE_ID: i32 = 4;

fn start_research(
    rt: &tokio::runtime::Runtime,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
    config: &Config,
    data: &mut wisland_render::M4PagesData,
    code: String,
) {
    let offset = if code.trim().to_ascii_lowercase().starts_with("us") {
        0
    } else {
        8
    };
    let date = (chrono::Utc::now() + chrono::TimeDelta::hours(offset)).date_naive();
    data.research_running = true;
    data.research_stage = "提交研究任务".into();
    data.research_progress = 0;
    data.research_symbol = code.clone();
    data.research_date = date.to_string();
    data.research_rating.clear();
    data.research_rating_cn.clear();
    data.research_summary.clear();
    data.research_risk.clear();
    data.research_cached = false;
    data.research_error.clear();
    data.research_sections.clear();
    data.research_active_section = 0;
    data.stock_details[3] = vec![format!("正在研究 {code}…")];
    let tx = tx.clone();
    let settings = config.clone();
    rt.spawn(async move {
        let report = research::run_with_progress(settings, &code, date, |stage, progress| {
            let _ = tx.send(AsyncMsg::ResearchProgress(stage, progress));
        })
        .await;
        let _ = tx.send(AsyncMsg::ResearchDone(report));
    });
}

fn page_content_height(expanded: &ExpandedRenderState) -> f32 {
    if expanded.active_tab == PageKey::Clipboard && expanded.clipboard_cards.is_empty() {
        150.0
    } else {
        expanded.active_tab.preferred_height()
    }
}
const DRAG_SLOP: f32 = 8.0;

enum AsyncMsg {
    Backdrop(backdrop::Viewport, Option<wisland_win32::CapturedBackdrop>),
    LauncherIcons(Vec<((String, String), Option<wisland_render::DecodedIcon>)>),
    Stocks(
        Vec<StockRowView>,
        Vec<wisland_services::stocks::StockAlert>,
        [String; 3],
    ),
    StockMinute(u64, String, Vec<f32>),
    StockSearchAdded(Result<(String, String, String), String>),
    Weather(u64, usize, Result<WeatherPageView, String>),
    WeatherCityAdded(Result<serde_json::Value, String>),
    Translated(Result<String, String>),
    Clash(ClashSnapshot),
    ClashDelay(String, Option<u32>),
    Brightness(Option<u32>),
    Radios(RadioState),
    Captured(String, bool),
    KnowledgeChanged,
    KnowledgeHealth(u64, String),
    Media(wisland_win32::MediaState),
    Lyrics(u64, Option<Arc<LyricsTrack>>),
    Notifications(Vec<wisland_win32::NotificationItem>),
    ActivationDone(String, bool),
    FundQuote(u64, Result<PublishedNav, String>),
    FundSimulation(u64, String, Vec<String>),
    ResearchProgress(String, u8),
    ResearchDone(Result<research::ResearchReportView, String>),
}

fn secondary_surface(
    renderer: &LiquidGlassRenderer,
    window: &IslandWindow,
) -> Result<(LiquidGlassRenderer, Option<DirectCompositionHost>), Box<dyn std::error::Error>> {
    let (width, height) = window.physical_size();
    if renderer.is_layered() {
        return Ok((renderer.layered_popup(window.hwnd(), width, height)?, None));
    }
    let host = DirectCompositionHost::new(window.hwnd())?;
    let surface = unsafe { renderer.popup_surface(host.visual_ptr(), width, height)? };
    host.commit()?;
    Ok((surface, Some(host)))
}

fn main() {
    let t_start = Instant::now();
    enable_per_monitor_dpi();
    let benchmark_mode = std::env::args().any(|a| a == "--benchmark");
    let profile_time = std::env::args().find_map(|arg| {
        let seconds = arg
            .strip_prefix("--profile-seconds=")?
            .parse::<u64>()
            .ok()?;
        (seconds > 0).then(|| Duration::from_secs(seconds))
    });
    if benchmark_mode || profile_time.is_some() {
        attach_parent_console();
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    if let Ok(exe) = std::env::current_exe()
        && let Some(root) = exe
            .ancestors()
            .skip(1)
            .find(|path| path.join("CUSTOM_BUILD").is_file())
        && let Err(error) = std::env::set_current_dir(root)
    {
        warn!(%error, "could not select Wisland application directory");
        return;
    }
    let mut root_hash = DefaultHasher::new();
    std::env::current_dir()
        .expect("read Wisland directory")
        .hash(&mut root_hash);
    let window_title = format!("Wisland Rust · {:016x}", root_hash.finish());
    let _instance = if benchmark_mode {
        None
    } else {
        match IslandInstance::acquire(&window_title) {
            Ok(Some(instance)) => Some(instance),
            Ok(None) => return,
            Err(error) => {
                warn!(%error, "could not acquire Wisland instance lock");
                return;
            }
        }
    };
    let config_path = PathBuf::from("config.json");
    let mut config = Config::load_or_default(&config_path);
    let mut isl_cfg = config.island();

    let scale = (isl_cfg.scale as f32).clamp(0.5, 2.5);
    let edge = isl_cfg.edge;
    let (mut win_w, mut win_h) = if use_composition_default(&config) {
        (WIN_W * scale, WIN_H * scale)
    } else {
        viewport_size(edge, scale, isl_cfg.expand_mode == "always")
    };
    let pos_frac = (isl_cfg.pos as f32).clamp(0.0, 1.0);

    let (work, target_dpi) = IslandWindow::monitor_work_rect(
        isl_cfg.screen as usize,
        config.get_str("island.screen_name").unwrap_or_default(),
    );
    let mut placement = Placement::new(work, target_dpi);
    let (initial_x, initial_y) = if edge.is_horizontal() {
        (
            work.x + work.w * pos_frac,
            if edge == Edge::Top {
                work.y
            } else {
                work.y + work.h
            },
        )
    } else {
        (
            if edge == Edge::Left {
                work.x
            } else {
                work.x + work.w
            },
            work.y + work.h * pos_frac,
        )
    };
    let high_performance = isl_cfg
        .gpu_preference
        .eq_ignore_ascii_case("high_performance");
    let preference = config.get_str("island.renderer").unwrap_or("auto");
    let force_gpu = std::env::args().any(|arg| arg == "--gpu");
    let gpu_pref = if preference == "warp" && !force_gpu {
        GpuPreference::Software
    } else if high_performance {
        GpuPreference::HighPerformance
    } else {
        GpuPreference::LowPower
    };
    let mut create = |composition: bool| -> Result<_, Box<dyn std::error::Error>> {
        let window = if composition {
            IslandWindow::new(win_w, win_h, &window_title)?
        } else {
            IslandWindow::new_layered(win_w, win_h, &window_title, false)?
        };
        window.set_keep_on_top(isl_cfg.keep_on_top);
        window.set_passthrough(isl_cfg.passthrough);
        placement.position_window(&window, PointF::new(initial_x, initial_y), win_w, win_h);
        let (w, h) = window.physical_size();
        let (host, renderer) = if composition {
            let host = DirectCompositionHost::new(window.hwnd())?;
            let renderer = unsafe {
                LiquidGlassRenderer::new_for_composition_visual(
                    host.visual_ptr(),
                    w,
                    h,
                    gpu_pref,
                    &isl_cfg.font_family,
                )?
            };
            host.commit()?;
            (Some(host), renderer)
        } else {
            let renderer =
                LiquidGlassRenderer::new_layered(window.hwnd(), w, h, &isl_cfg.font_family)?;
            (None, renderer)
        };
        Ok((window, host, renderer))
    };
    let use_composition = force_gpu || preference != "software";
    let (window, _composition, mut renderer) = match create(use_composition) {
        Err(error) if !force_gpu && preference == "auto" => {
            warn!(%error, "default renderer unavailable, trying alternate backend");
            create(false)
        }
        result => result,
    }
    .expect("failed to initialize island window and renderer");
    let mut excluded = window.set_exclude_from_capture(isl_cfg.exclude_from_capture)
        && isl_cfg.exclude_from_capture;
    let dpi = window.dpi_scale();
    let (phys_w, phys_h) = window.physical_size();

    // Capture initial screen backdrop BEFORE showing the window so frosted glass works out-of-the-box
    // even when exclude_from_capture == false (zero flicker).
    let mut has_initial_backdrop = false;
    let mut theme = ThemeState::new(isl_cfg.theme);

    let mut compact = CompactRenderState {
        mode: compact_view(&isl_cfg.compact_view),
        time_text: Local::now().format("%H:%M").to_string(),
        ..Default::default()
    };
    let mut expanded = ExpandedRenderState::default();
    let mut message_kinds = Vec::new();
    let mut body_preview = Vec::new();
    sync_message_modules(
        &config,
        &mut expanded,
        &mut compact,
        &mut message_kinds,
        &mut body_preview,
    );
    sync_tabs(&config, &mut expanded);
    let preferred = config
        .get_str("island.last_tab")
        .filter(|key| !key.is_empty())
        .or_else(|| config.get_str("island.default_tab"));
    expanded.active_tab = expanded
        .visible_tabs
        .iter()
        .copied()
        .find(|page| Some(page.as_str()) == preferred)
        .unwrap_or_default();
    if let Some(lang) = config.get_str("translate.target_language") {
        expanded.translate.target_lang = lang.to_owned();
    }
    if let Ok((_, label)) = translation::resolve(&config) {
        expanded.translate.platform_label = label;
    }
    expanded.home.launcher = home_state::extract_home_launchers(&config);
    expanded.home.pinned = isl_cfg.expand_mode == "always";
    expanded.home.passthrough = isl_cfg.passthrough;
    let mut launcher_icons_pending = true;

    let clash_config_dir = config
        .get_str("clash.config_dir")
        .map(|d| PathBuf::from(expand_env_vars(d)))
        .unwrap_or_default();

    let (init_w, init_h) = compact.size_hint_for_edge(edge);
    let mut geom = IslandGeometry::new(work, edge, pos_frac, init_w * scale, init_h * scale);
    geom.motion_mode = isl_cfg.motion;
    geom.set_layout_scale(scale);
    if !benchmark_mode {
        let initial = backdrop::Viewport {
            hwnd: 0,
            origin: window.screen_origin(),
            size: (phys_w, phys_h),
            excluded: true,
            edge,
        };
        if let Some(bd) = initial.read(body_bounds(&placement.to_client(&geom)), dpi) {
            renderer.upload_preblurred_backdrop(bd.width, bd.height, &bd.rgba, dpi);
            if isl_cfg.theme == ThemeMode::Auto && bd.luminance > 0.56 {
                theme = ThemeState::new(ThemeMode::Light);
                theme.set_mode(ThemeMode::Auto);
            }
            theme.feed_luminance(bd.luminance, 0.);
            has_initial_backdrop = true;
        }
    }
    if isl_cfg.expand_mode == "always" {
        geom.set_expanded(true, page_content_height(&expanded) * scale);
    }

    let hit_geom = Arc::new(Mutex::new(placement.to_client(&geom)));
    {
        let hit_geom = Arc::clone(&hit_geom);
        window.set_hit_test(Arc::new(move |pt: PointF| {
            hit_geom.lock().map(|g| g.hit_test(pt)).unwrap_or(false)
        }));
    }

    let mut hotkeys = HotkeyManager::default();
    if let Some(spec) = config.get_str("hotkeys.toggle") {
        let _ = hotkeys.register(window.hwnd(), HOTKEY_TOGGLE_ID, spec);
    }
    if let Some(spec) = config.get_str("hotkeys.clipboard") {
        let _ = hotkeys.register(window.hwnd(), HOTKEY_CLIPBOARD_ID, spec);
    }
    if let Some(spec) = config.get_str("hotkeys.translate") {
        let _ = hotkeys.register(window.hwnd(), HOTKEY_TRANSLATE_ID, spec);
    }
    let _tray = if !benchmark_mode {
        TrayIcon::new(&window, "Wisland (Rust)", default_tray_items()).ok()
    } else {
        None
    };

    if let Some(spec) = config.get_str("hotkeys.knowledge_capture")
        && !hotkeys.register(window.hwnd(), HOTKEY_KNOWLEDGE_ID, spec)
    {
        warn!("could not register knowledge capture hotkey");
    }

    let initial_geometry = placement.to_client(&geom);
    let paths = initial_geometry.build_paths();
    let initial_body = body_bounds(&initial_geometry);
    let mut last_input_rgn = paths.bounds(initial_body);
    if !renderer.is_layered() {
        window.set_input_region(last_input_rgn);
    }
    let first_frame = GlassFrame {
        viewport_logical: (win_w, win_h),
        dpi_scale: dpi,
        body_rect: initial_body,
        paths: &paths,
        palette: *theme.palette(),
        edge: geom.edge,
        breath_color: kind_light_color("feishu"),
        breath_alpha: geom.breath_alpha.x,
        breath_band_px: breath_band_px(&geom),
        use_backdrop: has_initial_backdrop,
        compact: Some(&compact),
        compact_alpha: 1.0,
        mini_blend: 0.0,
        expanded: None,
        expanded_alpha: 0.0,
    };
    renderer
        .render_frame(&first_frame)
        .expect("first frame render failed");
    window.show();

    let cold_start_ms = t_start.elapsed().as_secs_f64() * 1000.0;
    let rss_mb = process_working_set_mb();
    info!(
        cold_start_ms = format!("{cold_start_ms:.1}"),
        rss_mb = format!("{rss_mb:.1}"),
        gpu = %renderer.adapter_name(),
        "Wisland ready"
    );

    if benchmark_mode {
        println!(
            "BENCHMARK cold_start_ms={cold_start_ms:.2} rss_mb={rss_mb:.2} gpu=\"{}\"",
            renderer.adapter_name()
        );
        hotkeys.unregister_all(window.hwnd());
        return;
    }

    // Background Tokio runtime for non-blocking network services (Stocks, Weather, Translate, Clash).
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(6)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let (tx, mut rx) = mpsc::unbounded_channel::<AsyncMsg>();

    let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel::<ControlCommand>();
    let mut clash_snapshot = ClashSnapshot::default();
    {
        let tx = tx.clone();
        let initial_dir = clash_config_dir.clone();
        std::thread::spawn(move || run_controls_worker(initial_dir, ctrl_rx, &tx));
    }

    let mut stocks_worker = spawn_stocks(
        &rt,
        &config,
        expanded.visible_tabs.contains(&PageKey::Stocks),
        &tx,
    );
    let mut weather_cities = weather_ui::cities(&config);
    let mut weather_data: Vec<Option<WeatherPageView>> = vec![None; weather_cities.len()];
    let mut weather_selected = 0;
    let mut weather_pending_selection = None;
    let mut weather_generation = 0;
    let mut weather_worker = rt.spawn(weather_ui::run_weather_worker(
        config.clone(),
        weather_cities.clone(),
        weather_generation,
        tx.clone(),
    ));
    weather_ui::sync_views(
        &weather_cities,
        &weather_data,
        weather_selected,
        &mut expanded,
        &mut compact,
    );
    let ledger_path = PathBuf::from("data/fund_contributions.json");
    let mut fund_code = config
        .get_str("stocks.fund_code")
        .unwrap_or_default()
        .to_owned();
    let mut fund_request_id: u64 = 0;
    let mut minute_request_id: u64 = 0;
    let mut fund_quote: Option<PublishedNav> = None;
    let mut simulation_request_id = 0;
    let mut research_report: Option<String> = None;
    let init_utc = chrono::Utc::now();
    expanded.m4.stock_market_status = [
        format!("A股 · {}", stock_alerts::market_status("a", init_utc)),
        format!("港股 · {}", stock_alerts::market_status("hk", init_utc)),
        format!("美股 · {}", stock_alerts::market_status("us", init_utc)),
    ];
    expanded.m4.stock_details = [
        vec!["输入基金名称或六位代码，查询已公布净值".into()],
        funds::ledger_lines(funds::read_ledger(&ledger_path), &fund_code, None),
        vec!["用同一笔预算对比每周和每月定投".into()],
        vec!["本机行情分析或 TradingAgents API 研报".into()],
    ];
    if valid_code(&fund_code) {
        fund_request_id += 1;
        expanded.m4.fund_watch.status = format!("正在查询 {fund_code}…");
        query_fund(&rt, fund_request_id, fund_code.clone(), &tx);
    }

    // Lazily initialize OS services, ClipboardStore, and KnowledgeStore after first frame.
    let audio = AudioEndpoint::default();
    let meter = wisland_win32::audio::PeakMonitor::start();
    let mut lyrics_service = configured_lyrics(&config);
    let mut lyrics_job: Option<tokio::task::JoinHandle<()>> = None;
    let mut lyrics_track: Option<Arc<LyricsTrack>> = None;
    let mut lyric_key: Option<TrackKey> = None;
    let mut lyric_generation = 0u64;
    let mut retry_lyrics = Instant::now();
    let mut line_index = None;
    let (media_tx, media_rx) = std::sync::mpsc::channel();
    let mut timeline_visible = true;
    let media_worker = {
        let priority = extract_string_list(&config, "media.priority");
        let tx = tx.clone();
        std::thread::spawn(move || run_media_worker(priority, media_rx, &tx))
    };
    let mut activations = notifications::Activations::default();
    let mut desktop_popups = notifications::DesktopPopups::configured(&config, work, target_dpi);
    let mut notify_worker = spawn_notifications(&rt, &config, &tx);
    let mut controls_visible = false;
    let mut controls_since: Option<Instant> = None;

    let clip_path = PathBuf::from("data/clipboard.json");
    let mut clip_max = config.get_u64("clipboard.max").unwrap_or(10) as usize;
    let mut clip_store = ClipboardStore::load(&clip_path)
        .inspect_err(|error| {
            warn!(%error, "could not read clipboard history");
        })
        .ok();
    if let Some(store) = &clip_store {
        sync_clipboard_views(store, &clip_path, &mut expanded);
    }

    let knowledge_dir = PathBuf::from("data/knowledge");
    let mut knowledge_store = KnowledgeStore::open_queue(&knowledge_dir)
        .inspect_err(|error| {
            warn!(%error, "could not open knowledge queue");
        })
        .ok();
    if let Some(store) = &mut knowledge_store {
        if let Err(error) = store.reset_editing() {
            warn!(%error, "could not clear stale knowledge editor state");
        }
        sync_knowledge_views(store, &mut expanded);
    }
    let mut knowledge_sync = {
        let tx = tx.clone();
        rt.spawn(sync_queue(
            knowledge_dir.clone(),
            config.clone(),
            move || {
                let _ = tx.send(AsyncMsg::KnowledgeChanged);
            },
        ))
    };
    let (capture_tx, capture_rx) = std::sync::mpsc::channel();
    let capture_worker = {
        let tx = tx.clone();
        std::thread::spawn(move || {
            run_capture_worker(knowledge_dir, capture_rx, |summary, saved| {
                let _ = tx.send(AsyncMsg::Captured(summary, saved));
            })
        })
    };

    let mut minimized_for_maximize = false;
    let mut compact_on_maximize = config
        .get_bool("island.compact_on_maximize")
        .unwrap_or(true);
    let mut auto_cycle_s = config.get_u64("island.auto_cycle_s").unwrap_or(30);
    let mut media_auto_show = config.get_bool("media.auto_show").unwrap_or(true);
    let mut hover_expand = config.get_bool("island.hover_expand").unwrap_or(true);
    let mut hide_fullscreen = config.get_bool("island.hide_fullscreen").unwrap_or(true);
    let mut hover_expand_ms = config.get_u64("island.hover_expand_ms").unwrap_or(120);
    let mut collapse_delay_ms = config.get_u64("island.collapse_delay_ms").unwrap_or(320);
    let mut blur_interval = Duration::from_secs_f64(1.0 / isl_cfg.blur_fps.max(1) as f64);

    let mut running = true;
    let mut passthrough = isl_cfg.passthrough;
    let mut base_view = compact.mode;
    let mut display_hz = window.refresh_hz().clamp(24, 1000);
    let mut interaction_period = animation_period(display_hz);
    let mut last_tick = Instant::now();
    let mut previous_animation = false;
    let mut geometry_in_motion = false;
    let mut last_motion_frame = false;
    let mut last_capture = Instant::now() - Duration::from_secs(10);
    let mut last_background_change = Instant::now();
    let mut last_gpu_trim = Instant::now();
    let mut needs_gpu_trim = false;
    let mut frames_since_trim: u64 = 0;
    let mut last_service_poll = Instant::now();
    let mut last_blocker_scan = None;
    let mut last_cycle = Instant::now();
    let mut last_sig: u64 = 0;
    let mut last_clip_sequence = clipboard_sequence();
    let mut last_vol_key: Option<(u32, bool)> = None;
    let mut activity_until: Option<Instant> = None;
    let mut volume_until: Option<Instant> = None;
    let mut clipboard_copied_until: Option<Instant> = None;
    let mut hover_enter_at: Option<Instant> = None;
    let mut hover_leave_at: Option<Instant> = None;
    let mut breath_color = kind_light_color("feishu");
    let mut breath_started: Option<Instant> = None;
    let mut breath_until: Option<Instant> = None;
    let mut dirty = true;

    let mut last_compact_size = (init_w, init_h);
    let mut pointer_press: Option<PointerPress> = None;
    let mut tab_drag: Option<TabDragState> = None;
    let mut show_normal_compact = false;
    let mut fs_hidden = false;
    let mut backdrop_needs_refresh = false;
    let mut last_foreground_hwnd = IslandWindow::foreground_window();
    let mut capturing = false;
    let mut media_app_id = String::new();
    let mut settings_panel: Option<SettingsPanel> = None;
    let mut settings_request: Option<&'static str> = None;
    let mut last_settings_category = 0;
    let mut settings_dark = theme.palette().dark;
    wisland_win32::set_popup_theme_dark(settings_dark);
    let mut health_generation = 0;
    let mut apply_previous = None;
    let mut weather_refresh = false;
    let mut weather_reset_cache = false;
    let mut weather_add_busy = false;
    let mut weather_status_until = None;
    let mut previous_tab = expanded.active_tab;
    let mut nav_spring = wisland_core::spring::Spring::new(1.0, 340.0, 0.64, 0.003);
    let mut prev_stock_subtab = expanded.m4.stock_subtab;
    let mut stock_subtab_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let mut stock_subtab_slide_spring = wisland_core::spring::Spring::new(0.0, 380.0, 0.78, 0.004);
    let mut prev_stock_market = expanded.m4.stock_market;
    let mut stock_market_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let mut prev_research_sec = expanded.m4.research_active_section;
    let mut research_sec_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let mut prev_clash_mode_idx = 0usize;
    let mut clash_mode_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let mut wheel_remainder = 0.0_f32;
    let mut stock_wheel_remainder = 0.0_f32;
    let mut market_wheel_remainder = 0.0_f32;
    let mut compact_switch_at = None;
    let mut suppress_media_auto_show = false;
    let mut resume_until: Option<Instant> = None;
    let mut flash_processes = extract_flash_processes(&config);
    let mut last_flash_by_kind: BTreeMap<String, Instant> = BTreeMap::new();
    let mut pet = home_state::PetController::new(Instant::now());
    let mut cover_hover = wisland_core::spring::Spring::new(0.0, 260.0, 0.6, 0.004);
    let mut media_timeline = home_state::MediaTimeline::new(Instant::now());
    if let Some(vol) = audio.volume_status() {
        expanded.volume_pct = (vol.volume * 100.0).round() as u32;
        expanded.m4.volume_muted = vol.muted;
        expanded.home.muted = vol.muted;
        compact.volume = vol.volume;
        compact.muted = vol.muted;
        last_vol_key = Some((expanded.volume_pct, vol.muted));
    }

    let mut sample_at = Instant::now();
    let mut sample_cpu = profile_time.and_then(|_| wisland_win32::window::process_usage());
    let (mut loops, mut frames, mut captures) = (0_u64, 0_u64, 0_u64);
    while running {
        let now = Instant::now();
        if let Some(limit) = profile_time {
            let elapsed = now.duration_since(sample_at);
            let finished = now.duration_since(t_start) >= limit;
            if elapsed >= Duration::from_secs(1) || finished {
                if let Some(usage) = wisland_win32::window::process_usage() {
                    let cpu = sample_cpu.map_or(0., |last| {
                        (usage.cpu_seconds - last.cpu_seconds) * 1000.
                            / elapsed.as_secs_f64().max(0.001)
                    });
                    println!(
                        "PROFILE t={:.2} ws_mib={:.2} private_ws_mib={:.2} commit_mib={:.2} cpu_ms_s={cpu:.2} loops={loops} frames={frames} captures={captures} mode={:?} expanded={} tab={:?}",
                        t_start.elapsed().as_secs_f64(),
                        usage.working_set,
                        usage.private_working_set,
                        usage.private_commit,
                        compact.mode,
                        geom.expanded, expanded.active_tab,
                    );
                    sample_cpu = Some(usage);
                }
                sample_at = now;
                (loops, frames, captures) = (0, 0, 0);
            }
            if finished {
                break;
            }
            loops += 1;
        }
        // The time spent waiting on a static screen predates the input that
        // starts a new animation. Match the native display refresh step on wake.
        let wake_dt = (1.0 / display_hz as f32).min(1. / 60.);
        let dt = (now - last_tick)
            .as_secs_f32()
            .clamp(0.001, if previous_animation { 0.05 } else { wake_dt });
        last_tick = now;
        compact.anim_time_s = t_start.elapsed().as_secs_f32();

        // Drain async background messages (Stocks / Weather / Translate / Clash)
        while let Ok(msg) = rx.try_recv() {
            match msg {
                AsyncMsg::Backdrop(view, frame) => {
                    capturing = false;
                    if let Some(bd) = frame
                        && view.origin == window.screen_origin()
                        && view.size == window.physical_size()
                        && view.excluded == excluded
                        && view.edge == geom.edge
                    {
                        // Hysteresis needs repeated samples even when no pixels have changed.
                        if geom.mode == IslandMode::Anchored {
                            dirty |=
                                theme.feed_luminance(bd.luminance, t_start.elapsed().as_secs_f64());
                        }
                        if bd.signature != last_sig || !has_initial_backdrop {
                            last_background_change = now;
                            last_sig = bd.signature;
                            renderer.upload_preblurred_backdrop(
                                bd.width,
                                bd.height,
                                &bd.rgba,
                                window.dpi_scale(),
                            );
                            has_initial_backdrop = true;
                            dirty = true;
                        }
                    }
                }
                AsyncMsg::LauncherIcons(decoded) => {
                    renderer.apply_launcher_icons(decoded);
                    dirty |= geom.expanded && expanded.active_tab == PageKey::Home;
                }
                AsyncMsg::Stocks(rows, alerts, statuses) => {
                    expanded.m4.stocks = rows;
                    expanded.m4.stock_market_status = statuses;
                    if let Some(alert) = alerts.last() {
                        compact.activity = Some(ActivityBanner {
                            glyph: Glyphs::STOCK,
                            title: if alert.name.is_empty() {
                                alert.code.clone()
                            } else {
                                alert.name.clone()
                            },
                            sub: alert.text.clone(),
                            accent: Some(if alert.pct >= 0.0 {
                                theme.palette().up
                            } else {
                                theme.palette().down
                            }),
                        });
                        activity_until = Some(now + Duration::from_secs(5));
                    }
                    dirty = true;
                }
                AsyncMsg::StockMinute(req_id, code, points) if req_id == minute_request_id => {
                    if expanded
                        .m4
                        .stock_selected
                        .as_deref()
                        .is_some_and(|sel| sel.eq_ignore_ascii_case(&code))
                    {
                        expanded.m4.stock_minute_points = points;
                        expanded.m4.stock_minute_loading = false;
                        dirty = true;
                    }
                }
                AsyncMsg::StockMinute(..) => {}
                AsyncMsg::StockSearchAdded(outcome) => {
                    match outcome {
                        Ok((code, name, market)) => {
                            let mut list = extract_string_list(&config, "stocks.watchlist");
                            if !list.iter().any(|c| c.eq_ignore_ascii_case(&code)) {
                                list.push(code.clone());
                                config.set("stocks.watchlist", serde_json::json!(list));
                                if let Err(error) = config.save(&config_path) {
                                    warn!(%error, "could not save watchlist");
                                }
                                stocks_worker.abort();
                                stocks_worker = spawn_stocks(
                                    &rt,
                                    &config,
                                    config.get_bool("features.stocks").unwrap_or(true),
                                    &tx,
                                );
                            }
                            expanded.m4.stock_market = match market.as_str() {
                                "hk" => 1,
                                "us" => 2,
                                _ => 0,
                            };
                            expanded.m4.stock_status = if name.is_empty() {
                                format!("已添加 {code}")
                            } else {
                                format!("已添加 {name} ({code})")
                            };
                        }
                        Err(msg) => {
                            expanded.m4.stock_status = msg;
                        }
                    }
                    dirty = true;
                }
                AsyncMsg::FundQuote(req_id, result) if req_id == fund_request_id => {
                    match result {
                        Ok(quote) => {
                            let changed = quote.code != fund_code;
                            fund_code.clone_from(&quote.code);
                            expanded.m4.stock_details[0] = funds::quote_lines(&quote);
                            expanded.m4.fund_watch = FundWatchView {
                                code: quote.code.clone(),
                                name: quote.name.clone(),
                                date: quote.date.to_string(),
                                nav_text: format!("{:.4}", quote.nav),
                                change_text: quote
                                    .change
                                    .map(|pct| format!("{pct:+.2}%"))
                                    .unwrap_or_else(|| "--".into()),
                                is_up: quote.change.map(|pct| pct >= 0.0),
                                recent_navs: quote.recent_navs.clone(),
                                status: String::new(),
                            };
                            fund_quote = Some(quote);
                            if changed {
                                config.set("stocks.fund_code", serde_json::json!(&fund_code));
                                if let Err(error) = config.save(&config_path) {
                                    warn!(%error, "could not save selected fund");
                                }
                                expanded.m4.stock_details[2] =
                                    vec!["用同一笔预算对比每周和每月定投".into()];
                            }
                            expanded.m4.stock_details[1] = funds::ledger_lines(
                                funds::read_ledger(&ledger_path),
                                &fund_code,
                                fund_quote.as_ref(),
                            );
                        }
                        Err(error) => {
                            expanded.m4.fund_watch.status = error.clone();
                            let mut lines = vec![error];
                            if let Some(quote) = &fund_quote {
                                lines.extend(funds::quote_lines(quote));
                            }
                            expanded.m4.stock_details[0] = lines;
                        }
                    }
                    dirty = true;
                }
                AsyncMsg::FundSimulation(request_id, code, lines)
                    if code == fund_code && request_id == simulation_request_id =>
                {
                    expanded.m4.stock_details[2] = lines;
                    dirty = true;
                }
                AsyncMsg::FundQuote(..) | AsyncMsg::FundSimulation(..) => {}
                AsyncMsg::ResearchProgress(stage, progress) => {
                    let data = &mut expanded.m4;
                    data.stock_details[3] =
                        vec![format!("{} · {stage} {progress}%", data.research_symbol)];
                    data.research_stage = stage;
                    data.research_progress = progress;
                    dirty = true;
                }
                AsyncMsg::ResearchDone(result) => {
                    let data = &mut expanded.m4;
                    data.research_running = false;
                    match result {
                        Ok(report) => {
                            compact.activity = Some(ActivityBanner {
                                glyph: Glyphs::CHECK,
                                title: format!("{} 研报完成 · {}", report.symbol, report.rating_cn),
                                sub: String::new(),
                                accent: Some(theme.palette().on),
                            });
                            activity_until = Some(now + Duration::from_secs(6));
                            data.stock_details[3] = vec![
                                format!("{} · {}", report.symbol, report.date),
                                "点击报告区域查看全文".into(),
                            ];
                            data.research_stage = if report.cached {
                                "已完成（缓存）"
                            } else {
                                "已完成"
                            }
                            .into();
                            data.research_progress = 100;
                            data.research_symbol = report.symbol;
                            data.research_date = report.date;
                            data.research_rating = report.rating;
                            data.research_rating_cn = report.rating_cn;
                            data.research_summary = report.summary_points;
                            data.research_risk = report.risk_note;
                            data.research_cached = report.cached;
                            data.research_sections = report.sections;
                            research_report = Some(report.full_text);
                        }
                        Err(error) => {
                            data.research_stage = "研究失败".into();
                            data.stock_details[3] = vec![error.clone()];
                            data.research_error = error;
                        }
                    }
                    dirty = true;
                }
                AsyncMsg::Weather(generation, index, report)
                    if generation == weather_generation =>
                {
                    if let Some(slot) = weather_data.get_mut(index) {
                        match report {
                            Ok(report) => *slot = Some(report),
                            Err(error) => {
                                if let Some(view) = slot {
                                    view.error = error;
                                } else {
                                    *slot = Some(WeatherPageView {
                                        error,
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    }
                    weather_ui::sync_views(
                        &weather_cities,
                        &weather_data,
                        weather_selected,
                        &mut expanded,
                        &mut compact,
                    );
                    if !weather_add_busy && weather_status_until.is_none() {
                        expanded.m4.weather_status = if expanded.m4.weather.temp_text.is_empty() {
                            String::new()
                        } else {
                            expanded.m4.weather.error.clone()
                        };
                    }
                    dirty = true;
                }
                AsyncMsg::Weather(..) => {}
                AsyncMsg::WeatherCityAdded(result) => {
                    weather_add_busy = false;
                    let selected = result.and_then(|city| {
                        let mut candidate = config.clone();
                        weather_ui::add_city(&mut candidate, city.clone())?;
                        candidate
                            .save(&config_path)
                            .map_err(|error| error.to_string())?;
                        apply_previous = Some(std::mem::replace(&mut config, candidate));
                        Ok(city)
                    });
                    expanded.m4.weather_status = match selected {
                        Ok(city) => {
                            let label = format!(
                                "已添加{}",
                                weather_ui::city_name(&city).unwrap_or_default()
                            );
                            weather_pending_selection = Some(city);
                            label
                        }
                        Err(error) => error,
                    };
                    weather_status_until = Some(now + Duration::from_secs(4));
                    dirty = true;
                }
                AsyncMsg::Translated(res) => {
                    expanded.translate.busy = false;
                    expanded.translate.can_copy = res.is_ok();
                    expanded.translate.result_text = match res {
                        Ok(t) => t,
                        Err(e) => format!("翻译失败：{e}"),
                    };
                    dirty = true;
                }
                AsyncMsg::Captured(summary, saved) => {
                    if saved && let Some(store) = &knowledge_store {
                        sync_knowledge_views(store, &mut expanded);
                    }
                    compact.activity = Some(ActivityBanner {
                        glyph: if saved { Glyphs::CHECK } else { Glyphs::BOLT },
                        title: summary,
                        sub: String::new(),
                        accent: Some(theme.palette().on),
                    });
                    activity_until = Some(now + Duration::from_secs(4));
                    dirty = true;
                }
                AsyncMsg::KnowledgeHealth(generation, status) => {
                    if generation == health_generation
                        && let Some(settings) = settings_panel.as_mut()
                    {
                        settings.status(status);
                    }
                }
                AsyncMsg::KnowledgeChanged => {
                    if let Some(store) = &knowledge_store {
                        sync_knowledge_views(store, &mut expanded);
                        dirty |= geom.expanded && expanded.active_tab == PageKey::Knowledge;
                    }
                }
                AsyncMsg::Lyrics(generation, track) => {
                    if generation == lyric_generation {
                        lyrics_job = None;
                        retry_lyrics = now + Duration::from_secs(30);
                        lyrics_track = track;
                        dirty = true;
                    }
                }
                AsyncMsg::Media(m) => {
                    let was_playing = compact.media_playing;
                    if m.playing
                        && (!was_playing
                            || compact.media_title != m.title
                            || media_app_id != m.app_id)
                    {
                        suppress_media_auto_show = false;
                    }
                    if media_app_id != m.app_id || compact.media_title != m.title {
                        resume_until = None;
                    } else if was_playing && !m.playing && !m.title.is_empty() {
                        resume_until = Some(now + Duration::from_secs(6));
                    }
                    media_app_id.clone_from(&m.app_id);
                    if compact.can_play_pause!=m.can_play_pause || expanded.home.can_next!=m.can_next || expanded.home.can_prev!=m.can_prev {
                        compact.can_play_pause=m.can_play_pause;
                        expanded.home.can_play_pause=m.can_play_pause;
                        expanded.home.can_next=m.can_next;
                        expanded.home.can_prev=m.can_prev;
                        dirty=true;
                    }
                    let key = TrackKey::new(&m.app_id, &m.title, &m.artist, &m.album, m.duration_s);
                    let changed = lyric_key.as_ref() != Some(&key);
                    media_timeline.update(&m, now, changed);
                    dirty |= renderer.set_media_cover(m.cover.clone());
                    compact.accent = renderer.media_accent();
                    if changed {
                        lyric_generation += 1;
                        lyric_key = Some(key.clone());
                        retry_lyrics = now;
                        if let Some(job) = lyrics_job.take() {
                            job.abort();
                        }
                        lyrics_track = None;
                        compact.lyric_line = None;
                        line_index = None;
                        compact.previous_label.clear();
                        compact.media_label.clear();
                        dirty = true;
                    }
                    if lyrics_track.is_none()
                        && lyrics_job.is_none()
                        && now >= retry_lyrics
                        && m.supports_lyrics()
                        && let Some(service) = &lyrics_service
                    {
                        let service = Arc::clone(service);
                        let generation = lyric_generation;
                        let tx = tx.clone();
                        lyrics_job = Some(rt.spawn(async move {
                            let track = service.fetch_key(key).await;
                            let _ = tx.send(AsyncMsg::Lyrics(generation, track));
                        }));
                    }
                    let new_pos = media_timeline.current_position(now);
                    if expanded.home.duration != media_timeline.duration()
                        || expanded.home.can_seek != media_timeline.can_seek()
                        || expanded.home.position != new_pos
                    {
                        expanded.home.duration = media_timeline.duration();
                        expanded.home.can_seek = media_timeline.can_seek();
                        expanded.home.position = new_pos;
                        dirty |= geom.expanded && expanded.active_tab == PageKey::Home;
                    }
                    if m.title != compact.media_title
                        || m.artist != compact.media_artist
                        || m.playing != compact.media_playing
                    {
                        expanded.media_summary = if m.title.is_empty() {
                            "暂无正在播放的媒体".into()
                        } else if m.artist.is_empty() {
                            m.title.clone()
                        } else {
                            format!("{} · {}", m.title, m.artist)
                        };
                        expanded.home.media_title.clone_from(&m.title);
                        expanded.home.media_artist.clone_from(&m.artist);
                        expanded.home.media_playing = m.playing;
                        compact.media_title = m.title;
                        compact.media_artist = m.artist;
                        compact.media_playing = m.playing;
                        dirty = true;
                    }
                }
                AsyncMsg::ActivationDone(kind, opened) => {
                    let from_page = activations.finish(&kind, now);
                    if opened {
                        dirty |= clear_unread_kind(&mut expanded, &mut compact, &kind);
                        if from_page && geom.expanded && !expanded.home.pinned
                            && expanded.active_tab == PageKey::Messages
                        {
                            geom.set_expanded(false, page_content_height(&expanded) * scale);
                            dirty = true;
                        }
                    } else {
                        warn!(%kind, "could not confirm notification app activation");
                    }
                }
                AsyncMsg::Notifications(notes) => {
                    if !notes.is_empty() {
                        pet.surprise(now);
                    }
                    for mut note in notes {
                        if !message_kinds.contains(&note.kind) {
                            continue;
                        }
                        if !body_preview.contains(&note.kind) && note.kind != "dsh" {
                            note.body.clear();
                        }
                        let title = if !note.body.is_empty() && !note.sender.is_empty() {
                            note.sender
                        } else {
                            note.name
                        };
                        if note.body.is_empty() {
                            note.body = if note.kind == "mail" {
                                "新邮件"
                            } else {
                                "新消息"
                            }
                            .into();
                        }
                        if let Some((_, _, count)) = expanded
                            .m4
                            .msg_counts
                            .iter_mut()
                            .find(|(kind, _, _)| kind == &note.kind)
                        {
                            *count = count.saturating_add(1);
                        }
                        compact.activity = Some(ActivityBanner {
                            glyph: if note.kind == "mail" {
                                Glyphs::MAIL
                            } else {
                                Glyphs::MESSAGE
                            },
                            title: title.clone(),
                            sub: note.body.clone(),
                            accent: Some(kind_color(&note.kind)),
                        });
                        if let Some(popups) = &mut desktop_popups {
                            popups.show(
                                &renderer,
                                wisland_render::PopupItem::new(
                                    note.kind.clone(),
                                    title.clone(),
                                    note.body.clone(),
                                ),
                                now,
                            );
                        }
                        expanded.m4.msg_history.insert(
                            0,
                            MessageHistoryRow {
                                kind: note.kind.clone(),
                                title,
                                body: note.body,
                                time_label: Local::now().format("%H:%M").to_string(),
                            },
                        );
                        expanded.m4.msg_history.truncate(20);
                        if !compact.badges.contains(&note.kind) {
                            compact.badges.push(note.kind.clone());
                        }
                        expanded.msg_badge_count = expanded
                            .m4
                            .msg_counts
                            .iter()
                            .map(|(_, _, count)| count)
                            .sum();
                        breath_color = kind_light_color(&note.kind);
                        last_flash_by_kind.insert(note.kind.clone(), now);
                        breath_started = Some(now);
                        breath_until = Some(now + Duration::from_millis(3600));
                        compact.pet_surprise = 1.0;
                        activity_until = Some(now + Duration::from_secs(4));
                        dirty = true;
                    }
                }
                AsyncMsg::Clash(snap) => {
                    let speed = if snap.ok {
                        format!(
                            "↑ {}   ↓ {}",
                            fmt_speed_bps(snap.up_bps),
                            fmt_speed_bps(snap.down_bps)
                        )
                    } else {
                        String::new()
                    };
                    let node_label = if snap.ok && !snap.node.is_empty() {
                        let short = short_clash_node(&snap.node);
                        match snap.delay_ms {
                            Some(ms) => format!("{short}  {ms}ms"),
                            None => short.to_owned(),
                        }
                    } else {
                        String::new()
                    };
                    let changed = expanded.m4.clash_ok != snap.ok
                        || expanded.m4.clash_mode != snap.mode
                        || expanded.m4.clash_tun != snap.tun
                        || expanded.m4.clash_sysproxy != snap.sysproxy
                        || expanded.m4.clash_speed != speed
                        || expanded.m4.clash_node != node_label
                        || expanded.m4.clash_sub_used != snap.sub_used
                        || expanded.m4.clash_sub_total != snap.sub_total;
                    expanded.m4.clash_ok = snap.ok;
                    expanded.m4.clash_mode.clone_from(&snap.mode);
                    expanded.m4.clash_tun = snap.tun;
                    expanded.m4.clash_sysproxy = snap.sysproxy;
                    expanded.m4.clash_speed = speed;
                    expanded.m4.clash_node = node_label;
                    expanded.m4.clash_sub_used = snap.sub_used;
                    expanded.m4.clash_sub_total = snap.sub_total;
                    clash_snapshot = snap;
                    if changed && geom.expanded && expanded.active_tab == PageKey::Controls {
                        dirty = true;
                    }
                }
                AsyncMsg::ClashDelay(node, delay) => {
                    if node == clash_snapshot.node {
                        let short = short_clash_node(&node);
                        expanded.m4.clash_node = match delay {
                            Some(ms) => format!("{short}  {ms}ms"),
                            None => format!("{short}  超时"),
                        };
                        dirty |= geom.expanded && expanded.active_tab == PageKey::Controls;
                    }
                }
                AsyncMsg::Brightness(val) => {
                    if expanded.m4.brightness_pct != val {
                        expanded.m4.brightness_pct = val;
                        dirty |= geom.expanded && expanded.active_tab == PageKey::Controls;
                    }
                }
                AsyncMsg::Radios(radios) => {
                    let wifi_avail = radios.wifi.is_some();
                    let bt_avail = radios.bluetooth.is_some();
                    let wifi_on = radios.wifi.unwrap_or(false);
                    let bt_on = radios.bluetooth.unwrap_or(false);
                    if expanded.m4.wifi_on != wifi_on
                        || expanded.m4.bt_on != bt_on
                        || expanded.m4.wifi_available != wifi_avail
                        || expanded.m4.bt_available != bt_avail
                    {
                        expanded.m4.wifi_on = wifi_on;
                        expanded.m4.bt_on = bt_on;
                        expanded.m4.wifi_available = wifi_avail;
                        expanded.m4.bt_available = bt_avail;
                        dirty |= geom.expanded && expanded.active_tab == PageKey::Controls;
                    }
                }
            }
        }

        let phase = compact.anim_time_s % 4.2;
        compact.pet_blink = if phase > 4.02 {
            ((phase - 4.02) / 0.09).min(1.0)
        } else {
            0.0
        };
        compact.pet_look = (
            (compact.anim_time_s * 0.45).sin() * 0.65,
            (compact.anim_time_s * 0.3).cos() * 0.4,
        );
        if compact.pet_surprise > 0.01 {
            compact.pet_surprise = (compact.pet_surprise - dt * 0.5).max(0.0);
        }

        for ev in window.pump_events() {
            match ev {
                WinEvent::Quit => running = false,
                WinEvent::Hotkey { id } => match id {
                    HOTKEY_TOGGLE_ID => {
                        hover_enter_at = None;
                        hover_leave_at = None;
                        geom.set_expanded(!geom.expanded, page_content_height(&expanded) * scale);
                        dirty = true;
                    }
                    HOTKEY_CLIPBOARD_ID => {
                        expanded.active_tab = PageKey::Clipboard;
                        geom.set_expanded(true, page_content_height(&expanded) * scale);
                        dirty = true;
                    }
                    HOTKEY_TRANSLATE_ID => {
                        expanded.active_tab = PageKey::Translate;
                        geom.set_expanded(true, page_content_height(&expanded) * scale);
                        if let Some(txt) = read_clipboard_text() {
                            spawn_translation(&rt, &config, txt, &mut expanded, &tx);
                        }
                        dirty = true;
                    }
                    HOTKEY_KNOWLEDGE_ID => {
                        let mut materials: Vec<_> = read_clipboard_files()
                            .into_iter()
                            .map(Material::File)
                            .collect();
                        let max_bytes = config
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
                            let _ = tx.send(AsyncMsg::Captured(
                                "剪贴板中没有可收集的文字、截图或文件".into(),
                                false,
                            ));
                        } else {
                            let _ = capture_tx.send(CaptureRequest::new(materials, &config));
                        }
                    }
                    _ => {}
                },
                WinEvent::TrayCommand { id } => match id {
                    CMD_EXIT => running = false,
                    CMD_SETTINGS => settings_request = Some(""),
                    CMD_THEME_AUTO | CMD_THEME_LIGHT | CMD_THEME_DARK | CMD_THEME_ROUGE
                    | CMD_THEME_SKY => {
                        let mode = match id {
                            CMD_THEME_LIGHT => "light",
                            CMD_THEME_DARK => "dark",
                            CMD_THEME_ROUGE => "rouge",
                            CMD_THEME_SKY => "sky",
                            _ => "auto",
                        };
                        theme.set_mode(ThemeMode::from_str_lossy(mode));
                        config.set("island.theme", serde_json::json!(mode));
                        if let Err(error) = config.save(&config_path) {
                            warn!(%error, "could not save theme");
                        }
                        dirty = true;
                    }
                    CMD_TOGGLE_EXPAND => {
                        geom.set_expanded(!geom.expanded, page_content_height(&expanded) * scale);
                        dirty = true;
                    }
                    CMD_TOGGLE_PASSTHROUGH => {
                        passthrough = !passthrough;
                        window.set_passthrough(passthrough);
                        expanded.home.passthrough = passthrough;
                        config.set(
                            "island.passthrough",
                            serde_json::Value::Bool(passthrough),
                        );
                        let _ = config.save(&config_path);
                        if passthrough && geom.expanded && !expanded.home.pinned {
                            geom.set_expanded(
                                false,
                                page_content_height(&expanded) * scale,
                            );
                        }
                        dirty = true;
                    }
                    _ => {}
                },
                WinEvent::FilesDropped(paths) => {
                    let materials = paths.into_iter().map(Material::File).collect();
                    let _ = capture_tx.send(CaptureRequest::new(materials, &config));
                }
                WinEvent::TextDropped(text) => {
                    let _ = capture_tx.send(CaptureRequest::new(vec![Material::Text(text)], &config));
                }
                WinEvent::MouseWheel { delta, .. } if !geom.expanded && delta != 0.0 => {
                    let previous = compact.mode;
                    let selected = if matches!(
                        previous,
                        CompactViewMode::Clock | CompactViewMode::Pet | CompactViewMode::Media
                    ) {
                        previous
                    } else {
                        base_view
                    };
                    base_view = cycle_compact_view(selected, delta < 0.0);
                    suppress_media_auto_show = true;
                    last_cycle = now;
                    let key = match base_view {
                        CompactViewMode::Media => "music",
                        CompactViewMode::Pet => "pet",
                        _ => "clock",
                    };
                    config.set("island.compact_view", serde_json::json!(key));
                    if let Err(error) = config.save(&config_path) {
                        warn!(%error,"could not save compact view");
                    }
                    if geom.motion_mode != MotionMode::Quiet {
                        compact.switch_from = Some(previous);
                        compact.switch_direction = delta.signum();
                        compact.switch_progress = 0.0;
                        compact_switch_at = Some(now);
                        if geom.edge.is_horizontal() {
                            geom.w.v += 110.0 * delta.signum();
                        } else {
                            geom.h.v += 85.0 * delta.signum();
                        }
                    }
                    dirty = true;
                }
                WinEvent::MouseWheel { delta, logical } if geom.expanded => {
                    let body = body_bounds(&placement.to_client(&geom));
                    let logical = expanded.layout_point(body, logical);
                    if expanded.active_tab == PageKey::Stocks {
                        let zones = layout_expanded_hit_zones(body, &expanded);
                        if let Some(layout) = zones.stocks_layout.as_ref()
                            && on_tab_strip(&layout.subtabs, logical)
                        {
                            wheel_remainder = 0.0;
                            market_wheel_remainder = 0.0;
                            let steps = wheel_steps(&mut stock_wheel_remainder, delta);
                            if let Some(next) =
                                wheel_index(layout.subtabs.len(), expanded.m4.stock_subtab, steps)
                            {
                                expanded.m4.stock_subtab = next;
                                dirty = true;
                            }
                            continue;
                        }
                        if let Some(tabs) = zones
                            .stocks_layout
                            .as_ref()
                            .and_then(|layout| layout.market_tabs.as_ref())
                            && on_tab_strip(tabs, logical)
                        {
                            wheel_remainder = 0.0;
                            stock_wheel_remainder = 0.0;
                            let steps = wheel_steps(&mut market_wheel_remainder, delta);
                            if let Some(next) =
                                wheel_index(tabs.len(), expanded.m4.stock_market, steps)
                            {
                                select_market(&mut expanded.m4, next);
                                dirty = true;
                            }
                            continue;
                        }
                    }
                    stock_wheel_remainder = 0.0;
                    market_wheel_remainder = 0.0;
                    if expanded.active_tab == PageKey::Home {
                        let zones = layout_expanded_hit_zones(body, &expanded);
                        if let Some(home) = zones.home
                            && HomeLayout::contains(home.launcher_strip, logical)
                        {
                            let max_scroll = home.max_scroll(expanded.home.launcher.len());
                            if max_scroll > 0.0 {
                                let next = (expanded.home.launcher_scroll - delta * 64.0)
                                    .clamp(0.0, max_scroll);
                                if (next - expanded.home.launcher_scroll).abs() > 0.1 {
                                    expanded.home.launcher_scroll = next;
                                    dirty = true;
                                }
                                continue;
                            }
                        }
                    }
                    if logical.y >= body.y && logical.y <= body.y + PAD - 2.0 + NAV_H + 8.0 {
                        let steps = wheel_steps(&mut wheel_remainder, delta);
                        if let Some(next) =
                            wheel_tab(&expanded.visible_tabs, expanded.active_tab, steps)
                        {
                            expanded.active_tab = next;
                            dirty = true;
                        }
                        continue;
                    }
                    if expanded.active_tab == PageKey::Clipboard {
                        let zones = layout_expanded_hit_zones(body, &expanded);
                        if zones.clipboard_max_scroll > 0.0 {
                            let next = (expanded.clipboard_scroll - delta * 64.0)
                                .clamp(0.0, zones.clipboard_max_scroll);
                            if (next - expanded.clipboard_scroll).abs() > 0.1 {
                                expanded.clipboard_scroll = next;
                                dirty = true;
                            }
                        }
                        continue;
                    }
                    let (offset, count) = match expanded.active_tab {
                        PageKey::Knowledge => (
                            &mut expanded.knowledge_offset,
                            expanded.knowledge_total,
                        ),
                        _ => continue,
                    };
                    let old = *offset;
                    *offset = if delta > 0.0 {
                        offset.saturating_sub(2)
                    } else {
                        offset
                            .saturating_add(2)
                            .min(count.saturating_sub(6).div_ceil(2) * 2)
                    };
                    if old != *offset
                        && let Some(store) = &knowledge_store
                    {
                        sync_knowledge_views(store, &mut expanded);
                        dirty = true;
                    }
                }
                WinEvent::MouseUp {
                    button: MouseButton::Right,
                    logical,
                    ..
                } => {
                    let body = body_bounds(&placement.to_client(&geom));
                    let logical = expanded.layout_point(body, logical);
                    let zones = layout_expanded_hit_zones(body, &expanded);
                    if geom.expanded
                        && let Some(HomeTarget::Launcher(index)) = zones
                            .home
                            .and_then(|home| home.hit(logical, &expanded.home))
                    {
                        let current_name = expanded
                            .home
                            .launcher
                            .iter()
                            .find(|tile| tile.index == index)
                            .map(|tile| tile.name.clone())
                            .unwrap_or_default();
                        let action = window.choose_menu(&[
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
                                let _ = home_state::launch_home_item(&config, index);
                            }
                            Some(2) => {
                                if let Some(name) =
                                    prompt_text(window.hwnd(), "重命名应用", &current_name, false)
                                    && home_state::rename_launcher_item(&mut config, index, &name)
                                {
                                    let _ = config.save(&config_path);
                                    expanded.home.launcher =
                                        home_state::extract_home_launchers(&config);
                                    launcher_icons_pending = true;
                                    dirty = true;
                                }
                            }
                            Some(3) => {
                                if home_state::remove_launcher_item(&mut config, index) {
                                    let _ = config.save(&config_path);
                                    expanded.home.launcher =
                                        home_state::extract_home_launchers(&config);
                                    launcher_icons_pending = true;
                                    dirty = true;
                                }
                            }
                            _ => {}
                        }
                    } else if geom.expanded
                        && let Some(WeatherAction::City(index)) = zones.hit_weather(logical)
                        && let Some(city) = weather_cities.get(index)
                    {
                        let result =
                            weather_ui::pick_city(&window, &config, city).and_then(|candidate| {
                                if candidate != config {
                                    let pin_changed = candidate.get("weather.pinned_city")
                                        != config.get("weather.pinned_city");
                                    candidate
                                        .save(&config_path)
                                        .map_err(|error| error.to_string())?;
                                    apply_previous =
                                        Some(std::mem::replace(&mut config, candidate));
                                    if pin_changed {
                                        weather_pending_selection =
                                            Some(weather_ui::primary(&config));
                                    }
                                }
                                Ok(())
                            });
                        if let Err(error) = result {
                            expanded.m4.weather_status = error;
                            weather_status_until = Some(now + Duration::from_secs(4));
                        }
                        dirty = true;
                    } else if geom.expanded
                        && let Some(id) = zones.hit_clipboard_card(logical)
                        && let Some(store) = &mut clip_store
                        && let Some(item) = store.items().iter().find(|item| item.id == id)
                    {
                        let pin = if item.pinned {
                            "取消置顶"
                        } else {
                            "置顶"
                        };
                        let action = window.choose_menu(&[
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
                        if let Err(error) = store.save(&clip_path) {
                            warn!(%error, "could not save clipboard history");
                        }
                        sync_clipboard_views(store, &clip_path, &mut expanded);
                        dirty = true;
                    } else if geom.expanded
                        && let Some(id) = zones.hit_knowledge_card(logical)
                        && let Some(store) = &mut knowledge_store
                        && let Ok(Some(task)) = store.get(id)
                    {
                        if let Err(error) =
                            knowledge_capture::card_menu(&window, store, &task, &config)
                        {
                            let _ = tx.send(AsyncMsg::Captured(error, false));
                        }
                        sync_knowledge_views(store, &mut expanded);
                        dirty = true;
                    } else {
                        window.show_context_menu();
                    }
                }
                WinEvent::MouseDown {
                    button: MouseButton::Left,
                    screen,
                    logical,
                } => {
                    let local = placement.to_client(&geom);
                    if geom.mode != IslandMode::Dragging && local.hit_test(logical) {
                        let logical = if geom.expanded {
                            let point = expanded.layout_point(body_bounds(&local), logical);
                            expanded.pointer_down = true;
                            expanded.hover_pos = Some(point);
                            dirty = true;
                            point
                        } else {
                            logical
                        };
                        let mut nav_hit = false;
                        if geom.expanded {
                            let zones = layout_expanded_hit_zones(body_bounds(&local), &expanded);
                            if let Some(tab) = zones.hit_tab(logical) {
                                nav_hit = true;
                                if let Some((_, tab_r)) =
                                    zones.tabs.iter().find(|(k, _)| *k == tab)
                                {
                                    expanded.active_tab = tab;
                                    tab_drag = Some(TabDragState {
                                        key: tab,
                                        press_x: screen.x,
                                        offset_x: logical.x - tab_r.x,
                                        active: false,
                                        start_order: expanded.visible_tabs.clone(),
                                    });
                                    dirty = true;
                                }
                            } else if zones.hit_settings(logical) || zones.hit_search(logical) {
                                nav_hit = true;
                            }
                        }
                        pointer_press = Some(PointerPress {
                            at: now,
                            screen,
                            offset: PointF::new(
                                geom.cx.x - screen.x / placement.dpi,
                                geom.cy.x - screen.y / placement.dpi,
                            ),
                            dpi: placement.dpi,
                            foreground: IslandWindow::foreground_window(),
                            play: if minimized_for_maximize
                                && !show_normal_compact
                                && !geom.expanded
                            {
                                None
                            } else {
                                play_target(&local, &expanded, &compact, logical).map(|target| {
                                    (target, media_app_id.clone(), compact.media_title.clone())
                                })
                            },
                            no_drag: nav_hit,
                        });
                        if pointer_press.as_ref().is_some_and(PointerPress::compact_play) {
                            window.set_mouse_capture();
                            compact.play_pressed=true;
                            dirty=true;
                        }
                        hover_enter_at = None;
                        hover_leave_at = None;
                        if geom.expanded && expanded.active_tab == PageKey::Home {
                            let zones = layout_expanded_hit_zones(body_bounds(&local), &expanded);
                            let pressed = zones
                                .home
                                .and_then(|home| home.hit(logical, &expanded.home));
                            if pressed != expanded.home.pressed {
                                expanded.home.pressed = pressed;
                                dirty = true;
                            }
                        }
                    }
                }
                WinEvent::MouseMove {
                    logical, screen, left_down,
                } => {
                    hover_leave_at = None;
                    if let Some(drag) = tab_drag.as_mut() {
                        if !left_down {
                            if drag.active {
                                window.release_mouse_capture();
                                expanded.drag_tab = None;
                                expanded.drag_tab_lift = 0.0;
                                if expanded.visible_tabs != drag.start_order {
                                    save_tab_order(&mut config, &config_path, &expanded.visible_tabs);
                                }
                                dirty = true;
                            }
                            tab_drag = None;
                        } else if geom.expanded && expanded.visible_tabs.len() > 1 {
                            if !drag.active && (screen.x - drag.press_x).abs() >= DRAG_SLOP * placement.dpi {
                                drag.active = true;
                                window.set_mouse_capture();
                            }
                            if drag.active {
                                let zones = layout_expanded_hit_zones(
                                    body_bounds(&placement.to_client(&geom)),
                                    &expanded,
                                );
                                if let Some(idx) =
                                    expanded.visible_tabs.iter().position(|&k| k == drag.key)
                                    && let Some((_, cur_r)) = zones.tabs.get(idx)
                                    && let (Some((_, first_r)), Some((_, last_r))) =
                                        (zones.tabs.first(), zones.tabs.last())
                                {
                                    let lo = first_r.x - 6.0;
                                    let hi = (last_r.x + last_r.w - cur_r.w + 6.0).max(lo);
                                    let drag_x = (logical.x - drag.offset_x).clamp(lo, hi);
                                    let cx = drag_x + cur_r.w * 0.5;
                                    if idx > 0 && cx < zones.tabs[idx - 1].1.center().x {
                                        expanded.visible_tabs.swap(idx, idx - 1);
                                    } else if idx + 1 < zones.tabs.len()
                                        && cx > zones.tabs[idx + 1].1.center().x
                                    {
                                        expanded.visible_tabs.swap(idx, idx + 1);
                                    }
                                    expanded.drag_tab = Some(drag.key);
                                    expanded.drag_tab_x = drag_x;
                                    expanded.drag_tab_lift = 1.0;
                                    dirty = true;
                                }
                                continue;
                            }
                        }
                    }
                    if !left_down && geom.mode != IslandMode::Dragging && !compact.play_pressed {
                        pointer_press = None;
                        if expanded.home.pressed.take().is_some() {
                            dirty = true;
                        }
                    }
                    if pointer_press.is_none() && geom.expanded {
                        let body = body_bounds(&placement.to_client(&geom));
                        let logical = expanded.layout_point(body, logical);
                        let zones = layout_expanded_hit_zones(body, &expanded);
                        let home_hover = zones
                            .home
                            .and_then(|home| home.hit(logical, &expanded.home));
                        if home_hover != expanded.home.hover {
                            expanded.home.hover = home_hover;
                            dirty = true;
                        }
                        let over_media = zones
                            .home
                            .is_some_and(|home| HomeLayout::contains(home.media, logical));
                        cover_hover.to(if over_media { 1.0 } else { 0.0 }, None, None);
                        let weather_hover = zones.hit_weather(logical);
                        if weather_hover != expanded.m4.weather_hover {
                            expanded.m4.weather_hover = weather_hover;
                            dirty = true;
                        }
                        let clip_hover = zones.hit_clipboard_target(logical);
                        if clip_hover != expanded.clipboard_hover {
                            expanded.clipboard_hover = clip_hover;
                            dirty = true;
                        }
                        let hover = zones.hit_tab(logical);
                        if hover != expanded.hover_tab {
                            expanded.hover_tab = hover;
                            dirty = true;
                        }
                        // Movement inside a single button does not change its
                        // appearance. Invalidate only on a target boundary.
                        if expanded.hover_pos != Some(logical) || expanded.pointer_down != left_down {
                            let hovered = |p: PointF| (
                                (
                                    zones.hit_settings(p),
                                    zones.hit_search(p),
                                    zones.hit_message(p),
                                    zones.hit_message_action(p),
                                    zones.hit_knowledge_filter(p),
                                    zones.hit_knowledge_card(p),
                                    zones.hit_translate_source(p),
                                    zones.hit_translate_clipboard(p),
                                    zones.hit_translate_copy(p),
                                ),
                                (
                                    zones.hit_stocks(p),
                                    zones.hit_stock_subtab(p),
                                    zones.hit_stock_action(p),
                                    zones.hit_stock_research_report(p),
                                    zones.hit_control(p, &expanded.m4),
                                    zones.hit_volume_ratio(p).is_some(),
                                    zones.hit_clash_mode(p),
                                    zones.hit_media_prev(p),
                                    zones.hit_media_play(p),
                                    zones.hit_media_next(p),
                                    zones.hit_media_timeline(p).is_some(),
                                ),
                            );
                            dirty |= expanded.pointer_down != left_down
                                || expanded.hover_pos.is_none_or(|old| hovered(old) != hovered(logical));
                            expanded.hover_pos = Some(logical);
                            expanded.pointer_down = left_down;
                        }
                    } else if pointer_press.is_none()
                        && hover_expand
                        && !minimized_for_maximize
                        && isl_cfg.expand_mode == "hover"
                        && geom.mode == IslandMode::Anchored
                        && geom.hit_test(placement.client_to_display(logical))
                    {
                        let local=placement.to_client(&geom);
                        update_compact_hover(&mut compact,&local,logical,&mut hover_enter_at,now);
                    }
                }
                WinEvent::MouseUp {
                    button: MouseButton::Left,
                    logical,
                    screen,
                } => {
                    if std::mem::take(&mut expanded.pointer_down) {
                        dirty = true;
                    }
                    if let Some(drag) = tab_drag.take() {
                        // The pressed tab has already been selected. During its spring,
                        // a different tab can move beneath the same screen coordinate.
                        pointer_press = None;
                        if drag.active {
                            window.release_mouse_capture();
                            expanded.drag_tab = None;
                            expanded.drag_tab_lift = 0.0;
                            if expanded.visible_tabs != drag.start_order {
                                save_tab_order(&mut config, &config_path, &expanded.visible_tabs);
                            }
                            dirty = true;
                        }
                        continue;
                    }
                    let Some(press) = pointer_press.take() else {
                        continue;
                    };
                    if compact.play_pressed {
                        compact.play_pressed=false;
                        window.release_mouse_capture();
                        dirty=true;
                    }
                    if expanded.home.pressed.take().is_some() {
                        dirty = true;
                    }
                    if geom.mode == IslandMode::Dragging {
                        window.release_mouse_capture();
                        placement.drag_to(&mut geom, screen, press.offset);
                        placement.finish_drag(&mut geom, &mut config, &config_path);
                        dirty = true;
                        continue;
                    }
                    let local = placement.to_client(&geom);
                    let foreground = IslandWindow::foreground_window();
                    if (!press.compact_play() && !press.no_drag && !press.is_click(screen, foreground))
                        || press.foreground != foreground
                        || !local.hit_test(logical)
                    {
                        continue;
                    }
                    let logical = if geom.expanded {
                        expanded.layout_point(body_bounds(&local), logical)
                    } else {
                        logical
                    };
                    let release = if minimized_for_maximize
                        && !show_normal_compact
                        && !geom.expanded
                    {
                        None
                    } else {
                        play_target(&local, &expanded, &compact, logical)
                    };
                    if press.play.is_some() {
                        let capsule=press.compact_play();
                        if let Some(command) =
                            press.play_command(release, &media_app_id, &compact.media_title)
                        {
                            if capsule {resume_until=Some(now+Duration::from_secs(4));}
                            let _ = media_tx.send(command);
                        }
                        continue;
                    }
                    if release.is_none() {
                        if geom.expanded {
                            let bb = body_bounds(&local);
                            let zones = layout_expanded_hit_zones(bb, &expanded);
                            if zones.hit_settings(logical) {
                                settings_request =
                                    Some(if expanded.active_tab == PageKey::Knowledge {
                                        "knowledge"
                                    } else {
                                        ""
                                    });
                            } else if zones.hit_search(logical) {
                                if let Some(query) = prompt_text(
                                    window.hwnd(),
                                    "搜索知识材料",
                                    &expanded.knowledge_query,
                                    false,
                                ) {
                                    expanded.knowledge_query = query;
                                    expanded.knowledge_offset = 0;
                                    if let Some(store) = &knowledge_store {
                                        sync_knowledge_views(store, &mut expanded);
                                    }
                                    dirty = true;
                                }
                            } else if zones.hit_tab(logical).is_some() {
                                // Ignore releases which started outside the navigation strip.
                                continue;
                            } else if let Some(action) = zones.hit_weather(logical) {
                                match action {
                                    WeatherAction::City(index) => {
                                        weather_selected = index;
                                        weather_ui::sync_views(
                                            &weather_cities,
                                            &weather_data,
                                            weather_selected,
                                            &mut expanded,
                                            &mut compact,
                                        );
                                    }
                                    WeatherAction::Add if !weather_add_busy => {
                                        if let Some(query) = prompt_text(
                                            window.hwnd(),
                                            "添加城市 · 城市名 / 纬度,经度",
                                            "",
                                            false,
                                        ) {
                                            let query = query.trim().to_owned();
                                            if !query.is_empty() {
                                                weather_add_busy = true;
                                                weather_status_until = None;
                                                expanded.m4.weather_status =
                                                    format!("正在查找 {query}…");
                                                let tx = tx.clone();
                                                rt.spawn(async move {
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
                                            weather_ui::choose_city(&window, &config)
                                            && let Some(index) =
                                                weather_cities.iter().position(|entry| {
                                                    weather_ui::same_city(entry, &city)
                                                })
                                        {
                                            weather_selected = index;
                                            weather_ui::sync_views(
                                                &weather_cities,
                                                &weather_data,
                                                weather_selected,
                                                &mut expanded,
                                                &mut compact,
                                            );
                                        }
                                    }
                                    WeatherAction::Refresh => {
                                        weather_refresh = true;
                                        if !weather_add_busy {
                                            expanded.m4.weather_status = "正在刷新…".into();
                                            weather_status_until =
                                                Some(now + Duration::from_secs(2));
                                        }
                                    }
                                    WeatherAction::Add => {}
                                }
                                dirty = true;
                            } else if let Some(action) = zones.hit_message_action(logical) {
                                if action == 1 {
                                    for (_, _, count) in &mut expanded.m4.msg_counts {
                                        *count = 0;
                                    }
                                    compact.badges.clear();
                                    expanded.msg_badge_count = 0;
                                } else {
                                    settings_request = Some("notify");
                                }
                                dirty = true;
                            } else if let Some(kind) = zones.hit_message(logical) {
                                activations.request(&rt, &tx, kind, true, now, activation_task(&config, kind));
                            } else if let Some(target) = zones
                                .home
                                .and_then(|home| home.hit(logical, &expanded.home))
                            {
                                match target {
                                    HomeTarget::Previous if !expanded.home.can_prev => continue,
                                    HomeTarget::Play if !expanded.home.can_play_pause => continue,
                                    HomeTarget::Next if !expanded.home.can_next => continue,
                                    HomeTarget::Seek => {
                                        if let Some(ratio) = zones.hit_media_timeline(logical) {
                                            media_timeline.optimistic_seek(ratio, now);
                                            expanded.home.position =
                                                media_timeline.current_position(now);
                                            let _ = media_tx.send(MediaCommand::Seek {
                                                app: media_app_id.clone(),
                                                title: compact.media_title.clone(),
                                                ratio,
                                            });
                                            dirty = true;
                                        }
                                    }
                                    HomeTarget::Previous => {
                                        let _ = media_tx.send(MediaCommand::Previous {
                                            app: media_app_id.clone(),
                                            title: compact.media_title.clone(),
                                        });
                                    }
                                    HomeTarget::Play => {
                                        let _ = media_tx.send(MediaCommand::PlayPause {
                                            app: media_app_id.clone(),
                                            title: compact.media_title.clone(),
                                        });
                                    }
                                    HomeTarget::Next => {
                                        let _ = media_tx.send(MediaCommand::Next {
                                            app: media_app_id.clone(),
                                            title: compact.media_title.clone(),
                                        });
                                    }
                                    HomeTarget::Pet => {
                                        pet.tap(now);
                                        dirty = true;
                                    }
                                    HomeTarget::Pin => {
                                        let new_pinned = !expanded.home.pinned;
                                        let new_mode = if new_pinned { "always" } else { "hover" };
                                        isl_cfg.expand_mode = new_mode.to_owned();
                                        expanded.home.pinned = new_pinned;
                                        config.set(
                                            "island.expand_mode",
                                            serde_json::Value::String(new_mode.to_owned()),
                                        );
                                        config.set(
                                            "island.pinned",
                                            serde_json::Value::Bool(new_pinned),
                                        );
                                        let _ = config.save(&config_path);
                                        hover_enter_at = None;
                                        hover_leave_at = None;
                                        dirty = true;
                                    }
                                    HomeTarget::Passthrough => {
                                        passthrough = !passthrough;
                                        window.set_passthrough(passthrough);
                                        expanded.home.passthrough = passthrough;
                                        config.set(
                                            "island.passthrough",
                                            serde_json::Value::Bool(passthrough),
                                        );
                                        let _ = config.save(&config_path);
                                        if passthrough && geom.expanded && !expanded.home.pinned {
                                            geom.set_expanded(
                                                false,
                                                page_content_height(&expanded) * scale,
                                            );
                                        }
                                        dirty = true;
                                    }
                                    HomeTarget::Mute => {
                                        let next_muted = !expanded.home.muted;
                                        if audio.set_muted(next_muted) {
                                            expanded.home.muted = next_muted;
                                            compact.muted = next_muted;
                                            last_vol_key = Some((expanded.volume_pct, next_muted));
                                            dirty = true;
                                        }
                                    }
                                    HomeTarget::Settings => {
                                        settings_request = Some("");
                                    }
                                    HomeTarget::AddLauncher => {
                                        if let Some(path) =
                                            pick_open_file(window.hwnd(), "添加应用或文件")
                                            && home_state::add_launcher_item(&mut config, &path)
                                        {
                                            let _ = config.save(&config_path);
                                            expanded.home.launcher =
                                                home_state::extract_home_launchers(&config);
                                            launcher_icons_pending = true;
                                            dirty = true;
                                        }
                                    }
                                    HomeTarget::Launcher(index) => {
                                        let _ = home_state::launch_home_item(&config, index);
                                    }
                                }
                            } else if let Some(action) = zones.hit_stocks(logical) {
                                match action {
                                    StocksAction::Subtab(sub) => {
                                        expanded.m4.stock_subtab = sub;
                                    }
                                    StocksAction::Market(m) => {
                                        select_market(&mut expanded.m4, m);
                                    }
                                    StocksAction::SelectStock(code) => {
                                        if expanded
                                            .m4
                                            .stock_selected
                                            .as_deref()
                                            .is_some_and(|sel| sel.eq_ignore_ascii_case(&code))
                                        {
                                            expanded.m4.stock_selected = None;
                                            expanded.m4.stock_minute_points.clear();
                                            expanded.m4.stock_minute_loading = false;
                                        } else {
                                            let sym_hint = expanded
                                                .m4
                                                .stocks
                                                .iter()
                                                .find(|s| s.code.eq_ignore_ascii_case(&code))
                                                .map(|s| s.sym.clone());
                                            expanded.m4.stock_selected = Some(code.clone());
                                            expanded.m4.stock_minute_points.clear();
                                            expanded.m4.stock_minute_loading = true;
                                            minute_request_id += 1;
                                            let req_id = minute_request_id;
                                            let tx = tx.clone();
                                            rt.spawn(async move {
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
                                        expanded.m4.stock_selected = None;
                                        expanded.m4.stock_minute_points.clear();
                                        expanded.m4.stock_minute_loading = false;
                                    }
                                    StocksAction::ResearchSection(idx) => {
                                        expanded.m4.research_active_section = idx;
                                    }
                                    StocksAction::ResearchOpenFull => {
                                        if let Some(report) = &research_report {
                                            view_text(
                                                window.hwnd(),
                                                "个股研究报告",
                                                report,
                                            );
                                        }
                                    }
                                    StocksAction::DetailRemove(code) => {
                                        let mut list =
                                            extract_string_list(&config, "stocks.watchlist");
                                        list.retain(|c| !c.eq_ignore_ascii_case(&code));
                                        config.set("stocks.watchlist", serde_json::json!(list));
                                        if let Err(error) = config.save(&config_path) {
                                            warn!(%error, "could not save watchlist");
                                        }
                                        expanded
                                            .m4
                                            .stocks
                                            .retain(|s| !s.code.eq_ignore_ascii_case(&code));
                                        expanded.m4.stock_selected = None;
                                        expanded.m4.stock_minute_points.clear();
                                        expanded.m4.stock_minute_loading = false;
                                        expanded.m4.stock_status = format!("已移除 {code}");
                                        stocks_worker.abort();
                                        stocks_worker = spawn_stocks(
                                            &rt,
                                            &config,
                                            config.get_bool("features.stocks").unwrap_or(true),
                                            &tx,
                                        );
                                    }
                                    StocksAction::DetailResearch(code) => {
                                        expanded.m4.stock_subtab = 4;
                                        if !expanded.m4.research_running {
                                            research_report = None;
                                            start_research(
                                                &rt,
                                                &tx,
                                                &config,
                                                &mut expanded.m4,
                                                code,
                                            );
                                        }
                                    }
                                    StocksAction::ActionBtn => match expanded.m4.stock_subtab {
                                        0 => {
                                            if let Some(query) = prompt_text(
                                                window.hwnd(),
                                                "添加自选股（输入代码、名称或拼音，如 600519 / 茅台 / QQQ / 腾讯）",
                                                "",
                                                false,
                                            ) {
                                                let query = query.trim().to_owned();
                                                if !query.is_empty() {
                                                    if let Some((code, market)) =
                                                        normalize_stock_code(&query)
                                                    {
                                                        let _ = tx.send(
                                                            AsyncMsg::StockSearchAdded(Ok((
                                                                code,
                                                                String::new(),
                                                                market.to_owned(),
                                                            ))),
                                                        );
                                                    } else {
                                                        expanded.m4.stock_status =
                                                            format!("正在搜索 “{query}”…");
                                                        let tx = tx.clone();
                                                        rt.spawn(async move {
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
                                            let initial = if fund_code.is_empty() {
                                                "纳斯达克100ETF联接"
                                            } else {
                                                fund_code.as_str()
                                            };
                                            if let Some(query) = prompt_text(
                                                window.hwnd(),
                                                "查询场外基金（输入基金名称或六位代码，如 纳斯达克100ETF联接 / 006479）",
                                                initial,
                                                false,
                                            ) {
                                                let query = query.trim().to_owned();
                                                if !query.is_empty() {
                                                    fund_request_id += 1;
                                                    expanded.m4.fund_watch.status =
                                                        format!("正在查询 {query}…");
                                                    expanded.m4.stock_details[0] =
                                                        vec![format!("正在查询 {query}…")];
                                                    query_fund(&rt, fund_request_id, query, &tx);
                                                }
                                            }
                                        }
                                        2 if valid_code(&fund_code) => {
                                            let result = funds::read_ledger(&ledger_path).and_then(
                                                |ledger| {
                                                    let entries = ledger
                                                        .get(&fund_code)
                                                        .map_or(&[][..], Vec::as_slice);
                                                    let caption = format!(
                                                        "{fund_code} 定投记录，每行填写 YYYY-MM-DD 金额 份额"
                                                    );
                                                    let Some(text) = prompt_text(
                                                        window.hwnd(),
                                                        &caption,
                                                        &funds::edit_text(entries),
                                                        true,
                                                    ) else {
                                                        return Ok(ledger);
                                                    };
                                                    funds::replace_entries(
                                                        &ledger_path,
                                                        &fund_code,
                                                        entries,
                                                        &text,
                                                    )
                                                },
                                            );
                                            expanded.m4.stock_details[1] = funds::ledger_lines(
                                                result,
                                                &fund_code,
                                                fund_quote.as_ref(),
                                            );
                                        }
                                        3 if valid_code(&fund_code) => {
                                            let end = Local::now().date_naive();
                                            let start = end - chrono::Days::new(365);
                                            let initial = format!("{start} {end} 10000 0.15");
                                            let caption = "定投模拟，依次填写起始日期 结束日期 总预算 申购费率%";
                                            if let Some(text) = prompt_text(
                                                window.hwnd(),
                                                caption,
                                                &initial,
                                                false,
                                            ) {
                                                simulation_request_id += 1;
                                                match funds::simulation_request(&text) {
                                                    Ok(request) => {
                                                        expanded.m4.stock_details[2] =
                                                            vec!["正在读取历史净值…".into()];
                                                        let tx = tx.clone();
                                                        let code = fund_code.clone();
                                                        let request_id = simulation_request_id;
                                                        rt.spawn(async move {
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
                                                        expanded.m4.stock_details[2] = vec![error]
                                                    }
                                                }
                                            }
                                        }
                                        2 | 3 => {
                                            expanded.m4.stock_details
                                                [expanded.m4.stock_subtab - 1] =
                                                vec!["请先在「基金盯盘」查询基金".into()];
                                        }
                                        4 if !expanded.m4.research_running => {
                                            let active_m =
                                                stock_market_key(expanded.m4.stock_market);
                                            let default = expanded
                                                .m4
                                                .stock_selected
                                                .as_deref()
                                                .or_else(|| {
                                                    expanded
                                                        .m4
                                                        .stocks
                                                        .iter()
                                                        .find(|s| s.market == active_m)
                                                        .map(|s| s.code.as_str())
                                                })
                                                .or_else(|| {
                                                    expanded
                                                        .m4
                                                        .stocks
                                                        .first()
                                                        .map(|s| s.code.as_str())
                                                })
                                                .unwrap_or("usQQQ");
                                            if let Some(code) = prompt_text(
                                                window.hwnd(),
                                                "输入要研究的股票代码（如 usQQQ / usNVDA / hk00700）",
                                                default,
                                                false,
                                            ) {
                                                research_report = None;
                                                start_research(
                                                    &rt,
                                                    &tx,
                                                    &config,
                                                    &mut expanded.m4,
                                                    code,
                                                );
                                            }
                                        }
                                        _ => {}
                                    },
                                }
                                dirty = true;
                            } else if zones.hit_stock_research_report(logical)
                                && let Some(report) = &research_report
                            {
                                view_text(window.hwnd(), "个股研究报告", report);
                            } else if let Some(action) = zones.hit_control(logical, &expanded.m4) {
                                match action {
                                    ControlAction::VolumeMute => {
                                        let next_muted = !expanded.m4.volume_muted;
                                        if audio.set_muted(next_muted) {
                                            expanded.m4.volume_muted = next_muted;
                                            expanded.home.muted = next_muted;
                                            compact.muted = next_muted;
                                            last_vol_key = Some((expanded.volume_pct, next_muted));
                                            dirty = true;
                                        }
                                    }
                                    ControlAction::Volume(ratio) => {
                                        if audio.set_volume(ratio) {
                                            expanded.volume_pct = (ratio * 100.0).round() as u32;
                                            if ratio > 0.001 && expanded.m4.volume_muted {
                                                let _ = audio.set_muted(false);
                                                expanded.m4.volume_muted = false;
                                                expanded.home.muted = false;
                                                compact.muted = false;
                                            }
                                            last_vol_key = Some((
                                                expanded.volume_pct,
                                                expanded.m4.volume_muted,
                                            ));
                                            dirty = true;
                                        }
                                    }
                                    ControlAction::Brightness(ratio) => {
                                        let pct = (ratio * 100.0).round().clamp(0.0, 100.0) as u32;
                                        expanded.m4.brightness_pct = Some(pct);
                                        let _ = ctrl_tx.send(ControlCommand::SetBrightness(pct));
                                        dirty = true;
                                    }
                                    ControlAction::ClashOpen => {
                                        if let Some(app) = config.get_str("clash.app") {
                                            let _ = launch_app(app);
                                        }
                                    }
                                    ControlAction::ClashMode(mode) => {
                                        expanded.m4.clash_mode = mode.to_owned();
                                        let _ = ctrl_tx.send(ControlCommand::SetMode(mode));
                                        dirty = true;
                                    }
                                    ControlAction::ClashNodeMenu => {
                                        if !clash_snapshot.nodes.is_empty() {
                                            let mut items: Vec<TrayMenuItem> = clash_snapshot
                                                .nodes
                                                .iter()
                                                .take(40)
                                                .enumerate()
                                                .map(|(i, n)| {
                                                    let mark = if *n == clash_snapshot.node {
                                                        "✓ "
                                                    } else {
                                                        "   "
                                                    };
                                                    let short = short_clash_node(n);
                                                    let label = if n.contains('@') {
                                                        let prefix =
                                                            n.split('@').next().unwrap_or("");
                                                        format!("{mark}{short}  ({prefix})")
                                                    } else {
                                                        format!("{mark}{short}")
                                                    };
                                                    TrayMenuItem::Command {
                                                        id: (i + 1) as u16,
                                                        label,
                                                    }
                                                })
                                                .collect();
                                            let delay_id = (items.len() + 1) as u16;
                                            items.push(TrayMenuItem::Separator);
                                            items.push(TrayMenuItem::Command {
                                                id: delay_id,
                                                label: "   测试当前节点延迟".into(),
                                            });
                                            if let Some(choice) = window.choose_menu(&items) {
                                                if choice == delay_id {
                                                    let _ = ctrl_tx.send(
                                                        ControlCommand::TestDelay(
                                                            clash_snapshot.node.clone(),
                                                        ),
                                                    );
                                                } else if let Some(node) = clash_snapshot
                                                    .nodes
                                                    .get((choice - 1) as usize)
                                                {
                                                    let _ = ctrl_tx.send(
                                                        ControlCommand::SelectNode(
                                                            clash_snapshot.group.clone(),
                                                            node.clone(),
                                                        ),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    ControlAction::ToggleWifi => {
                                        if expanded.m4.wifi_available {
                                            let next = !expanded.m4.wifi_on;
                                            expanded.m4.wifi_on = next;
                                            let _ = ctrl_tx.send(ControlCommand::SetWifi(next));
                                            dirty = true;
                                        } else {
                                            let _ = launch_app("ms-settings:network-wifi");
                                        }
                                    }
                                    ControlAction::ToggleBluetooth => {
                                        if expanded.m4.bt_available {
                                            let next = !expanded.m4.bt_on;
                                            expanded.m4.bt_on = next;
                                            let _ =
                                                ctrl_tx.send(ControlCommand::SetBluetooth(next));
                                            dirty = true;
                                        } else {
                                            let _ = launch_app("ms-settings:bluetooth");
                                        }
                                    }
                                    ControlAction::ToggleSysProxy => {
                                        let next = !expanded.m4.clash_sysproxy;
                                        let port = config
                                            .get_u64("clash.proxy_port")
                                            .unwrap_or(7897)
                                            as u16;
                                        expanded.m4.clash_sysproxy = next;
                                        let _ = ctrl_tx
                                            .send(ControlCommand::SetSysProxy(next, port));
                                        dirty = true;
                                    }
                                    ControlAction::ToggleTun => {
                                        let next = !expanded.m4.clash_tun;
                                        expanded.m4.clash_tun = next;
                                        let _ = ctrl_tx.send(ControlCommand::SetTun(next));
                                        dirty = true;
                                    }
                                }
                            } else if let Some(filter) = zones.hit_knowledge_filter(logical) {
                                expanded.knowledge_filter = filter.to_owned();
                                expanded.knowledge_offset = 0;
                                if let Some(store) = &knowledge_store {
                                    sync_knowledge_views(store, &mut expanded);
                                }
                                dirty = true;
                            } else if let Some(id) = zones.hit_knowledge_card(logical)
                                && let Some(task) = knowledge_store
                                    .as_ref()
                                    .and_then(|store| store.get(id).ok().flatten())
                            {
                                let result: serde_json::Value =
                                    serde_json::from_str(&task.result).unwrap_or_default();
                                let text = [
                                    task.edited_body.as_deref().unwrap_or(&task.body),
                                    result["summary"].as_str().unwrap_or_default(),
                                    task.error.as_str(),
                                ]
                                .into_iter()
                                .filter(|item| !item.is_empty())
                                .collect::<Vec<_>>()
                                .join("\n\n");
                                let text = if text.trim().is_empty() {
                                    task.path.display().to_string()
                                } else {
                                    text
                                };
                                view_text(window.hwnd(), &task.name, &text);
                            } else if let Some(target) = zones.hit_clipboard_target(logical) {
                                if let Some(store) = &mut clip_store {
                                    match target {
                                        ClipboardTarget::Clear => {
                                            if store.clear_unpinned() {
                                                if let Err(error) = store.save(&clip_path) {
                                                    warn!(%error, "could not save clipboard history");
                                                }
                                                expanded.clipboard_scroll = 0.0;
                                                sync_clipboard_views(
                                                    store,
                                                    &clip_path,
                                                    &mut expanded,
                                                );
                                                dirty = true;
                                            }
                                        }
                                        ClipboardTarget::Pin(clip_id) => {
                                            store.toggle_pin(&clip_id);
                                            if let Err(error) = store.save(&clip_path) {
                                                warn!(%error, "could not save clipboard history");
                                            }
                                            sync_clipboard_views(store, &clip_path, &mut expanded);
                                            dirty = true;
                                        }
                                        ClipboardTarget::Delete(clip_id) => {
                                            store.remove(&clip_id);
                                            if let Err(error) = store.save(&clip_path) {
                                                warn!(%error, "could not save clipboard history");
                                            }
                                            sync_clipboard_views(store, &clip_path, &mut expanded);
                                            dirty = true;
                                        }
                                        ClipboardTarget::Copy(clip_id) => {
                                            if let Some(item) =
                                                store.items().iter().find(|item| item.id == clip_id)
                                                && item.copy_to_clipboard(&clip_path)
                                            {
                                                last_clip_sequence = clipboard_sequence();
                                                expanded.clipboard_copied_id = Some(clip_id);
                                                clipboard_copied_until =
                                                    Some(now + Duration::from_millis(900));
                                                dirty = true;
                                            }
                                        }
                                    }
                                }
                            } else if zones.hit_translate_copy(logical) {
                                if write_clipboard_text(&expanded.translate.result_text) {
                                    last_clip_sequence = clipboard_sequence();
                                }
                            } else if zones.hit_translate_source(logical)
                                && !expanded.translate.busy
                            {
                                if let Some(text) = prompt_text(
                                    window.hwnd(),
                                    "输入要翻译的文字",
                                    &expanded.translate.source_text,
                                    true,
                                ) {
                                    spawn_translation(&rt, &config, text, &mut expanded, &tx);
                                    dirty = true;
                                }
                            } else if zones.hit_translate_clipboard(logical) {
                                if let Some(txt) = read_clipboard_text() {
                                    spawn_translation(&rt, &config, txt, &mut expanded, &tx);
                                    dirty = true;
                                }
                            }
                        } else if minimized_for_maximize && !show_normal_compact {
                            show_normal_compact = true;
                            dirty = true;
                        } else if isl_cfg.expand_mode != "never"
                            && !compact.in_play_zone(body_bounds(&local), local.edge, logical)
                        {
                            geom.set_expanded(true, page_content_height(&expanded) * scale);
                            dirty = true;
                        }
                    }
                }
                WinEvent::CancelPointer => {
                    dirty |= std::mem::take(&mut expanded.pointer_down);
                    if let Some(drag) = tab_drag.take()
                        && drag.active
                    {
                        window.release_mouse_capture();
                        expanded.drag_tab = None;
                        expanded.drag_tab_lift = 0.0;
                        if expanded.visible_tabs != drag.start_order {
                            save_tab_order(&mut config, &config_path, &expanded.visible_tabs);
                        }
                        dirty = true;
                    }
                    dirty |= std::mem::take(&mut compact.play_pressed);
                    pointer_press = None;
                    hover_enter_at = None;
                    if expanded.home.pressed.take().is_some() {
                        dirty = true;
                    }
                    if geom.mode == IslandMode::Dragging {
                        placement.finish_drag(&mut geom, &mut config, &config_path);
                        dirty = true;
                    }
                }
                WinEvent::MouseLeave => {
                    dirty|=std::mem::take(&mut compact.play_hover);
                    dirty |= expanded.hover_tab.take().is_some();
                    dirty |= expanded.hover_pos.take().is_some();
                    dirty |= std::mem::take(&mut expanded.pointer_down);
                    dirty |= expanded.m4.weather_hover.take().is_some();
                    dirty |= expanded.clipboard_hover.take().is_some();
                    dirty |= expanded.home.hover.take().is_some();
                    dirty |= expanded.home.pressed.take().is_some();
                    cover_hover.to(0.0, None, None);
                    hover_enter_at = None;
                    if (geom.expanded || (minimized_for_maximize && show_normal_compact))
                        && geom.mode != IslandMode::Dragging
                        && isl_cfg.expand_mode == "hover"
                    {
                        hover_leave_at = Some(now);
                    }
                }
                WinEvent::DpiChanged { scale: new_dpi } => {
                    display_hz = window.refresh_hz().clamp(24, 1000);
                    interaction_period = animation_period(display_hz);
                    let (pw, ph) = window.physical_size();
                    renderer.resize(pw, ph, new_dpi);
                    dirty = true;
                }
                WinEvent::ShellFlash { hwnd } => {
                    if !is_shell_flash_candidate(hwnd) {
                        continue;
                    }
                    let exe = exe_name_of_hwnd(hwnd);
                    if let Some(app) = flash_processes.get(&exe) {
                        let deduped = last_flash_by_kind
                            .get(&app.kind)
                            .is_some_and(|prev| now.duration_since(*prev) < Duration::from_secs(8));
                        if !deduped {
                            last_flash_by_kind.insert(app.kind.clone(), now);
                            let ts = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs_f64();
                            let _ = tx.send(AsyncMsg::Notifications(vec![NotificationItem {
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
                WinEvent::Wake => {
                    if fs_hidden {
                        window.show();
                        fs_hidden = false;
                    }
                    show_normal_compact = true;
                    if passthrough {
                        passthrough = false;
                        window.set_passthrough(false);
                        expanded.home.passthrough = false;
                        config.set("island.passthrough", serde_json::Value::Bool(false));
                        let _ = config.save(&config_path);
                    }
                    hover_enter_at = None;
                    hover_leave_at = None;
                    geom.set_expanded(true, page_content_height(&expanded) * scale);
                    dirty = true;
                }
                _ => {}
            }
        }

        if let Some(request) = settings_request.take() {
            let selected = wisland_render::SETTINGS_CATEGORIES
                .iter()
                .position(|entry| entry.0 == request);
            if let Some(panel) = settings_panel.as_mut() {
                panel.raise(selected, &config);
            } else {
                match SettingsPanel::open(
                    &renderer,
                    &config,
                    placement.work,
                    placement.dpi,
                    selected.unwrap_or(last_settings_category),
                ) {
                    Ok(panel) => settings_panel = Some(panel),
                    Err(error) => {
                        warn!(%error,"could not open preferences");
                        let _ = tx.send(AsyncMsg::Captured("设置窗口打开失败".into(), false));
                    }
                }
            }
        }
        let panel_action = settings_panel
            .as_mut()
            .and_then(|panel| panel.poll(&config, &config_path));
        if let Some(action) = panel_action {
            let panel = settings_panel.as_mut().expect("open preferences");
            match action {
                PanelAction::Close => {
                    last_settings_category = panel.category();
                    health_generation += 1;
                    settings_panel = None;
                }
                PanelAction::Save => {
                    match settings_input::apply(
                        &panel.draft,
                        &config,
                        &config_path,
                        &window,
                        &mut hotkeys,
                        knowledge_store.as_ref(),
                    ) {
                        Ok(next) => {
                            if next != config {
                                apply_previous = Some(std::mem::replace(&mut config, next));
                            }
                            panel.saved(&config);
                        }
                        Err(error) => panel.status(error),
                    }
                }
                PanelAction::CheckConnection => {
                    health_generation += 1;
                    panel.status("正在检查连接…".into());
                    let cfg = panel.draft.config.clone();
                    let tx = tx.clone();
                    let generation = health_generation;
                    rt.spawn(async move {
                        let status = check_knowledge_health(&cfg).await;
                        let _ = tx.send(AsyncMsg::KnowledgeHealth(generation, status));
                    });
                }
            }
        }

        if let Some(previous) = apply_previous.take() {
            let next = config.island();
            let changed = |key: &str| config.get(key) != previous.get(key);
            if changed("island") {
                let previous_island = previous.island();
                if next.edge != previous_island.edge
                    || next.pos != previous_island.pos
                    || next.screen != previous_island.screen
                    || changed("island.screen_name")
                {
                    let (work, target_dpi) = IslandWindow::monitor_work_rect(
                        next.screen as usize,
                        config.get_str("island.screen_name").unwrap_or_default(),
                    );
                    placement = Placement::new(work, target_dpi);
                    let (width, height) = compact.size_hint_for_edge(next.edge);
                    let was_expanded = geom.expanded;
                    geom = IslandGeometry::new(
                        work,
                        next.edge,
                        next.pos as f32,
                        width * scale,
                        height * scale,
                    );
                    geom.set_layout_scale(scale);
                    geom.set_expanded(was_expanded, page_content_height(&expanded) * scale);
                    pointer_press = None;
                }
                theme.set_mode(next.theme);
                geom.motion_mode = next.motion;
                window.set_keep_on_top(next.keep_on_top);
                excluded = window.set_exclude_from_capture(next.exclude_from_capture)
                    && next.exclude_from_capture;
                if next.exclude_from_capture != isl_cfg.exclude_from_capture {
                    backdrop_needs_refresh = true;
                }
                passthrough = next.passthrough;
                window.set_passthrough(passthrough);
                expanded.home.passthrough = passthrough;
                expanded.home.pinned = next.expand_mode == "always";
                last_service_poll = now;
                if changed("island.avoid_other_islands")
                    && config.get_bool("island.avoid_other_islands") == Some(false)
                {
                    placement.adjust_for_blockers(&window, &mut geom, next.pos as f32, false);
                }
                if next.font_family != isl_cfg.font_family {
                    if let Some(settings) = settings_panel.as_mut() {
                        settings.refresh_font(&next.font_family);
                    }
                    if let Err(error) = renderer.set_font_family(&next.font_family) {
                        if let Some(settings) = settings_panel.as_mut() {
                            settings.status(format!("字体应用失败：{error}"));
                        }
                    }
                }
                if next.expand_mode != isl_cfg.expand_mode {
                    hover_enter_at = None;
                    hover_leave_at = None;
                    if next.expand_mode == "always" || next.expand_mode == "never" {
                        geom.set_expanded(
                            next.expand_mode == "always",
                            page_content_height(&expanded) * scale,
                        );
                    }
                }
                if changed("island.compact_view") {
                    base_view = compact_view(&next.compact_view);
                    suppress_media_auto_show = true;
                    last_cycle = now;
                }
                if changed("island.auto_cycle_s") {
                    last_cycle = now;
                }
                hover_expand_ms = config.get_u64("island.hover_expand_ms").unwrap_or(120);
                collapse_delay_ms = config.get_u64("island.collapse_delay_ms").unwrap_or(320);
                auto_cycle_s = config.get_u64("island.auto_cycle_s").unwrap_or(30);
                hover_expand = config.get_bool("island.hover_expand").unwrap_or(true);
                hide_fullscreen = config.get_bool("island.hide_fullscreen").unwrap_or(true);
                if !hide_fullscreen {
                    fs_hidden = false;
                    window.show();
                }
                compact_on_maximize = config
                    .get_bool("island.compact_on_maximize")
                    .unwrap_or(true);
                if !compact_on_maximize {
                    minimized_for_maximize = false;
                    show_normal_compact = false;
                }
                blur_interval = Duration::from_secs_f64(1.0 / next.blur_fps.max(1) as f64);
                sync_tabs(&config, &mut expanded);
                isl_cfg = next;
            }
            if changed("media") {
                media_auto_show = config.get_bool("media.auto_show").unwrap_or(true);
                if changed("media.priority") {
                    let _ = media_tx.send(MediaCommand::Priority(extract_string_list(
                        &config,
                        "media.priority",
                    )));
                }
                if changed("media.lyrics")
                    || changed("media.lyrics_sources")
                    || changed("media.lyrics_custom_url")
                {
                    if let Some(job) = lyrics_job.take() {
                        job.abort();
                    }
                    lyrics_service = configured_lyrics(&config);
                    lyric_generation += 1;
                    lyric_key = None;
                    lyrics_track = None;
                    compact.media_title.clear();
                    compact.lyric_line = None;
                }
            }
            if changed("weather") {
                weather_reset_cache = changed("weather.units") || changed("weather.api_key");
                weather_refresh = true;
            }
            if changed("stocks") || changed("island.hidden_tabs") {
                stocks_worker.abort();
                expanded.m4.stocks.clear();
                stocks_worker = spawn_stocks(
                    &rt,
                    &config,
                    expanded.visible_tabs.contains(&PageKey::Stocks),
                    &tx,
                );
            }
            if changed("notify") || changed("dsh") {
                sync_message_modules(
                    &config,
                    &mut expanded,
                    &mut compact,
                    &mut message_kinds,
                    &mut body_preview,
                );
                if changed("notify.modules")
                    || changed("notify.toast_apps")
                    || changed("notify.flash_processes")
                    || changed("dsh")
                {
                    flash_processes = extract_flash_processes(&config);
                    notify_worker.abort();
                    notify_worker = spawn_notifications(&rt, &config, &tx);
                }
            }
            if changed("notify.popup")
                || changed("island.exclude_from_capture")
                || changed("island.screen_name")
            {
                desktop_popups = notifications::DesktopPopups::configured(
                    &config,
                    placement.work,
                    placement.dpi,
                );
            }
            if changed("translate") {
                if let Ok((settings, label)) = translation::resolve(&config) {
                    expanded.translate.platform_label = label;
                    expanded.translate.target_lang = settings.target_lang;
                }
            }
            if changed("launcher") {
                expanded.home.launcher = home_state::extract_home_launchers(&config);
                let max_scroll = HomeLayout::new(RectF {
                    x: 0.0,
                    y: 0.0,
                    w: EXP_W - PAD * 2.0,
                    h: 240.0,
                })
                .max_scroll(expanded.home.launcher.len());
                expanded.home.launcher_scroll = expanded.home.launcher_scroll.clamp(0.0, max_scroll);
                launcher_icons_pending = true;
            }
            if changed("clipboard.max") {
                clip_max = config.get_u64("clipboard.max").unwrap_or(10) as usize;
            }
            if changed("clash") {
                let next_dir = config
                    .get_str("clash.config_dir")
                    .map(|dir| PathBuf::from(expand_env_vars(dir)))
                    .unwrap_or_default();
                let _ = ctrl_tx.send(ControlCommand::SetConfigDir(next_dir));
            }
            if changed("knowledge") {
                knowledge_sync.abort();
                let tx = tx.clone();
                knowledge_sync = rt.spawn(sync_queue(
                    PathBuf::from("data/knowledge"),
                    config.clone(),
                    move || {
                        let _ = tx.send(AsyncMsg::KnowledgeChanged);
                    },
                ));
                if let Some(store) = &knowledge_store {
                    sync_knowledge_views(store, &mut expanded);
                }
            }
            dirty = true;
        }
        if weather_refresh {
            weather_refresh = false;
            weather_worker.abort();
            weather_generation += 1;
            let desired = weather_pending_selection
                .take()
                .or_else(|| weather_cities.get(weather_selected).cloned());
            let next_cities = weather_ui::cities(&config);
            let next_data = next_cities
                .iter()
                .map(|city| {
                    if weather_reset_cache {
                        return None;
                    }
                    weather_cities
                        .iter()
                        .position(|previous| weather_ui::same_city(previous, city))
                        .and_then(|index| weather_data[index].clone())
                })
                .collect();
            weather_reset_cache = false;
            weather_selected = desired
                .as_ref()
                .and_then(|city| {
                    next_cities
                        .iter()
                        .position(|entry| weather_ui::same_city(entry, city))
                })
                .unwrap_or(0);
            weather_cities = next_cities;
            weather_data = next_data;
            weather_ui::sync_views(
                &weather_cities,
                &weather_data,
                weather_selected,
                &mut expanded,
                &mut compact,
            );
            weather_worker = rt.spawn(weather_ui::run_weather_worker(
                config.clone(),
                weather_cities.clone(),
                weather_generation,
                tx.clone(),
            ));
            dirty = true;
        }
        if weather_status_until.is_some_and(|deadline| now >= deadline) {
            weather_status_until = None;
            expanded.m4.weather_status = if expanded.m4.weather.temp_text.is_empty() {
                String::new()
            } else {
                expanded.m4.weather.error.clone()
            };
            dirty = true;
        }

        if expanded.active_tab != previous_tab {
            if expanded.active_tab == PageKey::Knowledge && let Some(store) = &knowledge_store {
                sync_knowledge_views(store, &mut expanded);
            }
            expanded.home.hover = None;
            expanded.home.pressed = None;
            expanded.clipboard_hover = None;
            expanded.m4.weather_hover = None;
            cover_hover.snap(0.);
            expanded.home.cover_hover = 0.;
            expanded.retarget_nav(previous_tab, geom.w.x);
            previous_tab = expanded.active_tab;
            nav_spring.snap(if geom.motion_mode == MotionMode::Quiet {
                1.0
            } else {
                0.0
            });
            nav_spring.to(1.0, None, None);
            dirty = true;
        }
        if nav_spring.is_at_rest() {
            nav_spring.snap(nav_spring.target);
        } else {
            nav_spring.step(dt);
        }
        let nav_val = nav_spring.x.clamp(-0.12, 1.12);
        if nav_spring.is_at_rest() {
            expanded.nav_origin = None;
        }
        expanded.nav_velocity = if geom.motion_mode == MotionMode::Full {
            nav_spring.v
        } else {
            0.
        };
        if expanded.nav_progress != nav_val && nav_val.is_finite() {
            expanded.nav_progress = nav_val;
            dirty = true;
        }

        // Secondary tab & pill springs (Stocks subtabs, A/HK/US market chips, Research sections, Clash modes)
        let quiet_motion = geom.motion_mode == MotionMode::Quiet;
        if expanded.m4.stock_subtab != prev_stock_subtab {
            let dir = if expanded.m4.stock_subtab > prev_stock_subtab {
                1.0_f32
            } else {
                -1.0_f32
            };
            prev_stock_subtab = expanded.m4.stock_subtab;
            if quiet_motion {
                stock_subtab_spring.snap(prev_stock_subtab as f32);
                stock_subtab_slide_spring.snap(0.0);
            } else {
                stock_subtab_spring.to(prev_stock_subtab as f32, None, None);
                stock_subtab_slide_spring.snap(dir);
                stock_subtab_slide_spring.to(0.0, None, None);
            }
            dirty = true;
        }
        if expanded.m4.stock_market != prev_stock_market {
            prev_stock_market = expanded.m4.stock_market;
            if quiet_motion {
                stock_market_spring.snap(prev_stock_market as f32);
            } else {
                stock_market_spring.to(prev_stock_market as f32, None, None);
            }
            dirty = true;
        }
        if expanded.m4.research_active_section != prev_research_sec {
            prev_research_sec = expanded.m4.research_active_section;
            if quiet_motion {
                research_sec_spring.snap(prev_research_sec as f32);
            } else {
                research_sec_spring.to(prev_research_sec as f32, None, None);
            }
            dirty = true;
        }
        let clash_idx = if expanded.m4.clash_mode.eq_ignore_ascii_case("global") {
            1
        } else if expanded.m4.clash_mode.eq_ignore_ascii_case("direct") {
            2
        } else {
            0
        };
        if clash_idx != prev_clash_mode_idx {
            prev_clash_mode_idx = clash_idx;
            if quiet_motion {
                clash_mode_spring.snap(clash_idx as f32);
            } else {
                clash_mode_spring.to(clash_idx as f32, None, None);
            }
            dirty = true;
        }
        for (spring, field) in [
            (&mut stock_subtab_spring, &mut expanded.m4.stock_subtab_anim),
            (
                &mut stock_subtab_slide_spring,
                &mut expanded.m4.stock_subtab_slide,
            ),
            (&mut stock_market_spring, &mut expanded.m4.stock_market_anim),
            (&mut research_sec_spring, &mut expanded.m4.research_sec_anim),
            (&mut clash_mode_spring, &mut expanded.m4.clash_mode_anim),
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

        expanded.m4.stock_subtab_velocity = if geom.motion_mode == MotionMode::Full {
            stock_subtab_spring.v
        } else {
            0.
        };

        // A queued mouse-up may trail the physical button. Allow it to arrive,
        // but never turn motion after release into a new drag or move a live drag.
        if let Some(press) = &pointer_press {
            let fg = IslandWindow::foreground_window();
            let held = press.is_held(IslandWindow::left_button_down(), fg);
            if fg != press.foreground || (!held && now.duration_since(press.at) > Duration::from_millis(1500)) {
                if compact.play_pressed || geom.mode == IslandMode::Dragging || expanded.drag_tab.is_some() {
                    window.release_mouse_capture();
                }
                if geom.mode == IslandMode::Dragging {
                    placement.finish_drag(&mut geom, &mut config, &config_path);
                }
                if let Some(drag) = tab_drag.take() && drag.active && expanded.visible_tabs != drag.start_order {
                    save_tab_order(&mut config, &config_path, &expanded.visible_tabs);
                }
                expanded.drag_tab = None;
                expanded.drag_tab_lift = 0.;
                expanded.pointer_down = false;
                expanded.home.pressed = None;
                compact.play_pressed = false;
                pointer_press = None;
                hover_enter_at = None;
                dirty = true;
            } else if held && let Some(screen) = IslandWindow::cursor_position() {
                if geom.mode != IslandMode::Dragging && press.can_start_drag(screen, held) {
                    window.set_mouse_capture();
                    geom.begin_drag();
                    hover_enter_at = None;
                    hover_leave_at = None;
                    dirty = true;
                }
                if geom.mode == IslandMode::Dragging {
                    dirty |= placement.drag_to(&mut geom, screen, press.offset);
                }
            }
        }

        // The button can move under a stationary pointer when a lyric changes width.
        let play_zone_hover = if !geom.expanded
            && !(minimized_for_maximize && !show_normal_compact)
            && compact.mode == CompactViewMode::Media
            && !passthrough
            && geom.mode == IslandMode::Anchored
            && let Some(p) = IslandWindow::cursor_position()
        {
            let (x, y) = window.screen_origin();
            let point = PointF::new(
                (p.x - x as f32) / placement.dpi,
                (p.y - y as f32) / placement.dpi,
            );
            let body = body_bounds(&placement.to_client(&geom));
            let in_zone = compact.in_play_zone(body, geom.edge, point);
            let over = compact.hit_play(body, geom.edge, point);
            dirty |= over != compact.play_hover;
            compact.play_hover = over;
            if in_zone || compact.play_pressed {
                hover_enter_at = None;
            }
            in_zone
        } else {
            compact.play_hover = false;
            false
        };
        // Apply debounced hover expand & collapse delays (eliminates border flicker).
        if let Some(t) = hover_enter_at {
            if !geom.expanded && now.duration_since(t) >= Duration::from_millis(hover_expand_ms) {
                hover_enter_at = None;
                if !passthrough && !fs_hidden && pointer_press.is_none()
                    && geom.mode == IslandMode::Anchored
                    && IslandWindow::cursor_position().is_some_and(|p| {
                        geom.hit_test(PointF::new(p.x / placement.dpi, p.y / placement.dpi))
                    })
                {
                    geom.set_expanded(true, page_content_height(&expanded) * scale);
                    dirty = true;
                }
            }
        }
        if let Some(t) = hover_leave_at {
            if geom.mode != IslandMode::Dragging
                && pointer_press.is_none()
                && now.duration_since(t) >= Duration::from_millis(collapse_delay_ms)
            {
                hover_leave_at = None;
                // A viewport change may generate WM_MOUSELEAVE even when the
                // cursor never left the island. Check the current contour.
                let still_inside = !passthrough && IslandWindow::cursor_position().is_some_and(|p| {
                    geom.hit_test(PointF::new(p.x / placement.dpi, p.y / placement.dpi))
                });
                if still_inside {
                    // Cursor is still inside the island; let the next real WM_MOUSELEAVE collapse it.
                } else if geom.expanded {
                    expanded.hover_tab = None;
                    show_normal_compact = false;
                    geom.set_expanded(false, page_content_height(&expanded) * scale);
                    dirty = true;
                } else if minimized_for_maximize && show_normal_compact {
                    show_normal_compact = false;
                    dirty = true;
                }
            }
        }

        // Brief 160ms dwell prevents fast wheel sweeps across Controls from
        // spawning PowerShell (brightness) or WinRT radio queries.
        let controls_active = if !fs_hidden && geom.expanded && expanded.active_tab == PageKey::Controls {
            now.duration_since(*controls_since.get_or_insert(now)) >= Duration::from_millis(160)
        } else {
            controls_since = None;
            false
        };
        if controls_active != controls_visible {
            controls_visible = controls_active;
            let _ = ctrl_tx.send(ControlCommand::Visible(controls_active));
        }
        if launcher_icons_pending {
            launcher_icons_pending = false;
            let keys = home_state::launcher_icon_keys(&expanded.home.launcher);
            let tx = tx.clone();
            rt.spawn_blocking(move || {
                let decoded = wisland_render::decode_launcher_icons(&keys);
                let _ = tx.send(AsyncMsg::LauncherIcons(decoded));
            });
        }

        // Periodic OS service polling (~4 Hz).
        if now.duration_since(last_service_poll) >= Duration::from_millis(250) {
            last_service_poll = now;

            let new_time = Local::now().format("%H:%M").to_string();
            if new_time != compact.time_text {
                compact.time_text = new_time;
                dirty = true;
            }

            let hug = config.get_bool("island.hug_fullscreen").unwrap_or(true);
            if expanded.msg_badge_count > 0 {
                let fg_exe = foreground_exe_name();
                if let Some(app) = flash_processes.get(&fg_exe)
                    && clear_unread_kind(&mut expanded, &mut compact, &app.kind)
                {
                    dirty = true;
                }
            }
            if hide_fullscreen || compact_on_maximize || hug {
                let fg = query_foreground_state(window.hwnd());
                if hide_fullscreen {
                    if fg.is_fullscreen && !fs_hidden {
                        fs_hidden = true;
                        hover_enter_at = None;
                        hover_leave_at = None;
                        if geom.expanded {
                            geom.set_expanded(false, page_content_height(&expanded) * scale);
                        }
                        window.hide();
                        renderer.trim_unused_surfaces();
                    } else if !fg.is_fullscreen && fs_hidden {
                        fs_hidden = false;
                        window.show();
                        dirty = true;
                    }
                } else if fs_hidden {
                    fs_hidden = false;
                    window.show();
                    dirty = true;
                }
                if !fg.is_own_process {
                    let maximized = compact_on_maximize && !fg.is_fullscreen && fg.is_maximized;
                    if maximized != minimized_for_maximize {
                        minimized_for_maximize = maximized;
                        show_normal_compact = false;
                        hover_enter_at = None;
                        if maximized && isl_cfg.expand_mode != "always" && geom.expanded {
                            geom.set_expanded(false, page_content_height(&expanded) * scale);
                        }
                        dirty = true;
                    }
                }
                if geom.mode == IslandMode::Anchored
                    && let Some(bounds) =
                        window.display_bounds(hug && !hide_fullscreen && fg.is_fullscreen)
                {
                    dirty |= placement.update_work_area(
                        bounds, &mut geom, config.get_f64("island.pos").unwrap_or(0.5) as f32,
                    );
                }
            }
            if !fs_hidden
                && !geom.expanded
                && pointer_press.is_none()
                && hover_enter_at.is_none()
                && geom.mode == IslandMode::Anchored
                && geom.w.is_at_rest() && geom.h.is_at_rest()
                && last_blocker_scan
                    .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(1))
                && config
                    .get_bool("island.avoid_other_islands")
                    .unwrap_or(true)
            {
                last_blocker_scan = Some(now);
                dirty |= placement.adjust_for_blockers(
                    &window,
                    &mut geom,
                    config.get_f64("island.pos").unwrap_or(0.5) as f32,
                    true,
                );
            }

            if let Some(vol) = audio.volume_status() {
                expanded.volume_pct = (vol.volume * 100.0).round() as u32;
                if expanded.home.muted != vol.muted || expanded.m4.volume_muted != vol.muted {
                    expanded.home.muted = vol.muted;
                    expanded.m4.volume_muted = vol.muted;
                    dirty = true;
                }
                let key = (expanded.volume_pct, vol.muted);
                if last_vol_key.is_some_and(|prev| prev != key) {
                    compact.volume = vol.volume;
                    compact.muted = vol.muted;
                    volume_until = Some(now + Duration::from_millis(1800));
                    dirty = true;
                }
                last_vol_key = Some(key);
            }

            let sequence = clipboard_sequence();
            if sequence != last_clip_sequence {
                last_clip_sequence = sequence;
                if let Some(store) = &mut clip_store {
                    let changed = if let Some((extension, bytes)) =
                        read_clipboard_image(16 * 1024 * 1024)
                    {
                        store
                            .push_image(&clip_path, extension, &bytes, clip_max)
                            .inspect_err(|error| warn!(%error, "could not save clipboard image"))
                            .unwrap_or(false)
                    } else {
                        read_clipboard_text().is_some_and(|text| store.push_text(&text, clip_max))
                    };
                    if changed {
                        if let Err(error) = store.save(&clip_path) {
                            warn!(%error, "could not save clipboard history");
                        }
                        sync_clipboard_views(store, &clip_path, &mut expanded);
                        dirty = true;
                    }
                }
            }
        }

        if auto_cycle_s > 0
            && !geom.expanded
            && !passthrough
            && now.duration_since(last_cycle) >= Duration::from_secs(auto_cycle_s)
        {
            last_cycle = now;
            if matches!(base_view, CompactViewMode::Clock | CompactViewMode::Pet) {
                base_view = if base_view == CompactViewMode::Clock {
                    CompactViewMode::Pet
                } else {
                    CompactViewMode::Clock
                };
                dirty = true;
            }
        }

        if clipboard_copied_until.is_some_and(|until| now >= until) {
            clipboard_copied_until = None;
            if expanded.clipboard_copied_id.take().is_some() {
                dirty = true;
            }
        }
        if let (Some(t0), Some(t1)) = (breath_started, breath_until) {
            if now >= t1 {
                breath_started = None;
                breath_until = None;
                geom.breath_alpha.snap(0.0);
                dirty = true;
            } else {
                let elapsed = now.duration_since(t0).as_secs_f32();
                let remain = t1.duration_since(now).as_secs_f32();
                let env = wisland_core::spring::smooth(elapsed / 0.45)
                    * wisland_core::spring::smooth(remain / 1.1);
                let wave = 0.5 - 0.5 * (elapsed * std::f32::consts::TAU * 0.5).cos();
                let k = env * (0.26 + 0.74 * wave);
                geom.breath_alpha.snap(k);
                dirty = true;
            }
        } else if geom.breath_alpha.x > 0.001 {
            geom.breath_alpha.snap(0.0);
            dirty = true;
        }
        let resolved_mode = if volume_until.is_some_and(|t| now < t) {
            CompactViewMode::Volume
        } else if activity_until.is_some_and(|t| now < t) {
            CompactViewMode::Activity
        } else if media_auto_show
            && !suppress_media_auto_show
            && (compact.media_playing
                || (compact.mode == CompactViewMode::Media
                    && (play_zone_hover
                        || compact.play_hover
                        || compact.play_pressed
                        || resume_until.is_some_and(|until| now < until))))
            && !compact.media_title.is_empty()
        {
            CompactViewMode::Media
        } else {
            base_view
        };
        if let Some(start) = compact_switch_at {
            let elapsed = now.duration_since(start).as_secs_f32();
            compact.switch_progress = wisland_core::spring::smooth(elapsed / 0.26);
            if elapsed >= 0.26 || geom.expanded {
                compact.switch_from = None;
                compact_switch_at = None;
            }
            dirty = true;
        }
        let live_pos = media_timeline.current_position(now);
        let progress_changed = expanded.home.position != live_pos;
        if progress_changed {
            expanded.home.position = live_pos;
        }
        if !cover_hover.is_at_rest() {
            cover_hover.step(dt);
            expanded.home.cover_hover = cover_hover.x.clamp(0.0, 1.0);
            dirty |= geom.expanded && expanded.active_tab == PageKey::Home;
        }

        let lyric_position = live_pos.map(|pos| pos + 0.15);
        let line = lyric_position.and_then(|pos| lyrics_track.as_ref()?.line_at(pos));
        let index = line.map(|(i, _)| i);
        compact.lyric_timing = index.and_then(|i| {
            let track = lyrics_track.as_ref()?;
            let start = track.lines.get(i)?.time_s;
            let end = track.lines.get(i + 1)
                .map_or(media_timeline.duration(), |next| next.time_s);
            let duration = if end > start {
                (end - start).min(10.0)
            } else {
                5.0
            };
            Some(((lyric_position? - start).max(0.0) as f32, duration as f32))
        });
        let lyric_changed = line_index != index
            || (compact.media_label.is_empty() && !compact.media_title.is_empty());
        if lyric_changed {
            line_index = index;
            compact.lyric_line = line
                .map(|(_, s)| s)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            compact.previous_label = std::mem::take(&mut compact.media_label);
            compact.media_label = compact.lyric_line.clone().unwrap_or_else(|| {
                if compact.media_artist.is_empty() {
                    compact.media_title.clone()
                } else {
                    format!("{}  ·  {}", compact.media_title, compact.media_artist)
                }
            });
            compact.label_width = renderer.measure_media_text(&compact.media_label);
            compact.label_since = compact.anim_time_s;
        }
        compact.quiet = geom.motion_mode == MotionMode::Quiet;
        let mode_changed = resolved_mode != compact.mode;
        compact.mode = resolved_mode;
        let mini_active = minimized_for_maximize
            && !show_normal_compact
            && geom.mode == IslandMode::Anchored
            && !geom.expanded
            && resolved_mode != CompactViewMode::Activity
            && resolved_mode != CompactViewMode::Volume;
        let (cw, ch) = if mini_active {
            if geom.edge.is_horizontal() {
                (MINI_LENGTH, MINI_DEPTH)
            } else {
                (MINI_DEPTH, MINI_LENGTH)
            }
        } else {
            compact.size_hint_for_edge(geom.edge)
        };
        if last_compact_size != (cw, ch)
            && !compact.play_pressed
            && !compact.play_hover
            && !play_zone_hover
        {
            last_compact_size = (cw, ch);
            geom.set_compact_size(cw * scale, ch * scale);
        }
        if geom.expanded {
            let want_h = page_content_height(&expanded) * scale;
            let want_total =
                want_h + wisland_core::state::NAV_H + wisland_core::state::PAD * 2.0 + 6.0;
            if (geom.h.target - want_total).abs() > 1.0 {
                geom.set_expanded(true, want_h);
            }
        }
        dirty |= lyric_changed || mode_changed;

        let animate_media = !fs_hidden
            && !mini_active
            && ((!geom.expanded
                && matches!(compact.mode, CompactViewMode::Media | CompactViewMode::Pet))
                || (geom.expanded && expanded.active_tab == PageKey::Home));
        // Always keep timeline active while media is playing so KuGou duration,
        // progress bar, and synced lyrics are immediately ready in every mode.
        let need_timeline = compact.media_playing
            || (animate_media && (geom.expanded || compact.mode == CompactViewMode::Media));
        if timeline_visible != need_timeline {
            timeline_visible = need_timeline;
            let _ = media_tx.send(MediaCommand::Timeline(need_timeline));
        }
        let peak_now = if compact.media_playing && animate_media {
            let p = meter.sample();
            compact.audio_peak = compact.audio_peak * 0.6 + p * 0.4;
            compact.audio_peak
        } else {
            compact.audio_peak *= 0.85;
            0.0
        };
        compact.advance_bars(dt);
        geom.music_wave = (animate_media
            && !geom.expanded
            && compact.mode == CompactViewMode::Media
            && compact.media_playing)
            .then_some((peak_now, compact.anim_time_s));
        if mini_active && geom.motion_mode != MotionMode::Quiet {
            dirty = true;
        }
        if compact.mode == CompactViewMode::Media
            && !mini_active
            && !geom.expanded
            && (compact.media_playing
                || (!compact.quiet
                    && (compact.anim_time_s - compact.label_since < 0.33
                        || (geom.edge.is_horizontal() && compact.label_width > cw - 120.))))
        {
            dirty = true;
        }
        let pet_active = !fs_hidden
            && !mini_active
            && ((geom.expanded && expanded.active_tab == PageKey::Home)
                || (!geom.expanded && compact.mode == CompactViewMode::Pet));
        if pet_active {
            let local_geom = placement.to_client(&geom);
            let bb = body_bounds(&local_geom);
            let (origin_x, origin_y) = window.screen_origin();
            let cursor_local = IslandWindow::cursor_position().map(|pt| {
                PointF::new(
                    (pt.x - origin_x as f32) / placement.dpi,
                    (pt.y - origin_y as f32) / placement.dpi,
                )
            });
            let (pet_center, pet_rect, pet_scale) = if geom.expanded {
                let zones = layout_expanded_hit_zones(bb, &expanded);
                let rect = zones.home.map(|h| h.pet).unwrap_or(bb);
                (rect.center(), rect, 2.3)
            } else {
                (bb.center(), bb, 1.0)
            };
            let (look_px, near) = if let Some(cur) = cursor_local {
                let expanded_rect = RectF {
                    x: pet_rect.x - 24.0,
                    y: pet_rect.y - 24.0,
                    w: pet_rect.w + 48.0,
                    h: pet_rect.h + 48.0,
                };
                (
                    PointF::new(cur.x - pet_center.x, cur.y - pet_center.y),
                    HomeLayout::contains(expanded_rect, cur),
                )
            } else {
                (PointF::new(0.0, 0.0), false)
            };
            let frame = pet.step(
                now,
                dt,
                look_px,
                near,
                pet_scale,
                compact.media_playing,
                peak_now,
            );
            let pet_changed = if geom.expanded {
                frame.visibly_differs(&expanded.home)
            } else {
                frame.visibly_differs_compact(&compact)
            };
            if pet_changed {
                frame.apply_home(&mut expanded.home);
                frame.apply_compact(&mut compact);
            }
            dirty |= pet_changed || progress_changed;
        }

        let popups_animating = desktop_popups.as_mut().is_some_and(|popups| {
            popups.update(theme.palette(), now, |kind| {
                activations.request(&rt, &tx, kind, false, now, activation_task(&config, kind));
            })
        });
        if settings_dark != theme.palette().dark {
            settings_dark = theme.palette().dark;
            wisland_win32::set_popup_theme_dark(settings_dark);
            if let Some(panel) = settings_panel.as_mut() {
                panel.invalidate();
            }
        }
        if let Some(panel) = settings_panel.as_mut() {
            panel.render(theme.palette());
        }
        let fg_now = IslandWindow::foreground_window();
        if fg_now != last_foreground_hwnd {
            last_foreground_hwnd = fg_now;
            backdrop_needs_refresh = true;
        }
        let previous_mode = geom.mode;
        let animating = geom.step(dt);
        let final_geometry_frame = geometry_in_motion && !animating;
        geometry_in_motion = animating;
        previous_animation = animating || !nav_spring.is_at_rest() || !cover_hover.is_at_rest()
            || !stock_subtab_spring.is_at_rest() || !stock_market_spring.is_at_rest()
            || !research_sec_spring.is_at_rest() || !clash_mode_spring.is_at_rest()
            || compact_switch_at.is_some() || pet_active || (animate_media && compact.media_playing);
        // Keep GPU DirectComposition swap chains at a fixed size so expand and
        // collapse never trigger SetWindowPos + ResizeBuffers stretch-flashes.
        // Only the software layered backend shrinks its CPU DIB when collapsed.
        let viewport = if !renderer.is_layered() || geom.mode != IslandMode::Anchored {
            (WIN_W * scale, WIN_H * scale)
        } else {
            let small = viewport_size(geom.edge, scale, false);
            if geom.expanded || (animating && (win_w > small.0 || win_h > small.1)) {
                viewport_size(geom.edge, scale, true)
            } else {
                small
            }
        };
        let center = PointF::new(geom.cx.x, geom.cy.x);
        let resized = !fs_hidden
            && viewport != (win_w, win_h)
            && placement.resize_window(&window, center, viewport);
        if resized {
            (win_w, win_h) = viewport;
            last_input_rgn = RectF::default();
            dirty = true;
        }
        let motion_frame = animating || geom.mode != IslandMode::Anchored
            || !nav_spring.is_at_rest() || tab_drag.as_ref().is_some_and(|d| d.active)
            || !stock_subtab_spring.is_at_rest() || !stock_market_spring.is_at_rest()
            || !research_sec_spring.is_at_rest() || !clash_mode_spring.is_at_rest();
        if motion_frame {
            needs_gpu_trim = true;
            last_gpu_trim = now;
        } else if (needs_gpu_trim && now.duration_since(last_gpu_trim) >= Duration::from_secs(4))
            || (frames_since_trim >= 450 && now.duration_since(last_gpu_trim) >= Duration::from_secs(15))
        {
            needs_gpu_trim = false;
            frames_since_trim = 0;
            last_gpu_trim = now;
            renderer.trim_idle_driver_memory();
        }
        let redraw = !fs_hidden && (animating || dirty || previous_mode != geom.mode
            || final_geometry_frame || last_motion_frame != motion_frame);
        if redraw {
            let moved = !resized && placement.position_window(&window, center, win_w, win_h);
            if moved || resized {
                backdrop_needs_refresh = true;
                last_sig = 0;
                let (pw, ph) = window.physical_size();
                renderer.resize(pw, ph, window.dpi_scale());
            }
        }
        // Never start a capture for the previous location after resize or drag.
        let capture_interval = if geom.mode != IslandMode::Anchored {
            Duration::from_millis(50)
        } else if geom.expanded && (animating || !nav_spring.is_at_rest()) {
            blur_interval.max(Duration::from_millis(450))
        } else if !animating && now.duration_since(last_background_change) > Duration::from_secs(2)
        {
            // A foreground switch, drag or resize bypasses the idle delay.
            let stable = now.duration_since(last_background_change) > Duration::from_secs(6);
            blur_interval.max(Duration::from_millis(if stable { 1250 } else { 500 }))
        } else if geom.expanded {
            blur_interval.max(Duration::from_millis(350))
        } else if mini_active {
            blur_interval.max(Duration::from_millis(500))
        } else {
            blur_interval.max(Duration::from_millis(250))
        };
        // Pause backdrop capture during anchored spring/tab animations so
        // SetWindowDisplayAffinity + DwmFlush never interferes with smooth motion.
        let anim_pause_capture =
            geom.mode == IslandMode::Anchored && (animating || !nav_spring.is_at_rest());
        if !fs_hidden
            && !capturing
            && !anim_pause_capture
            && ((backdrop_needs_refresh && (geom.mode == IslandMode::Anchored || resized))
                || now.duration_since(last_capture) >= capture_interval)
        {
            backdrop_needs_refresh = false;
            last_capture = now;
            captures += 1;
            capturing = true;
            let view = backdrop::Viewport {
                hwnd: window.hwnd(),
                origin: window.screen_origin(),
                size: window.physical_size(),
                excluded,
                edge: geom.edge,
            };
            let body = body_bounds(&placement.to_client(&geom));
            let dpi = window.dpi_scale();
            let tx = tx.clone();
            rt.spawn_blocking(move || {
                let _ = tx.send(AsyncMsg::Backdrop(view, view.read(body, dpi)));
            });
        }
        if redraw {
            let local = placement.to_client(&geom);
            if let Ok(mut guard) = hit_geom.lock() {
                *guard = local.clone();
            }
            let paths = local.build_paths();
            let bb = body_bounds(&local);
            let (len, dep) = if geom.edge.is_horizontal() {
                (bb.w, bb.h)
            } else {
                (bb.h, bb.w)
            };
            let mini_blend = if minimized_for_maximize && geom.mode == IslandMode::Anchored {
                wisland_core::spring::smooth(
                    1.0 - ((len - MINI_LENGTH * scale).abs() / (16.0 * scale))
                        .max((dep - MINI_DEPTH * scale).abs() / (8.0 * scale)),
                )
            } else {
                0.0
            };
            let (cw, _) = compact.size_hint_for_edge(geom.edge);
            let exp_t =
                ((geom.w.x - cw * scale) / ((EXP_W - cw).max(1.0) * scale)).clamp(0.0, 1.0);
            let compact_alpha = (1.0 - exp_t * 2.5).clamp(0.0, 1.0) * (1.0 - mini_blend);
            let expanded_alpha = ((exp_t - 0.55) / 0.45).clamp(0.0, 1.0);

            let region = paths.bounds(bb);
            // Avoid repeated SetWindowRgn calls during spring animation; clear
            // once while moving (WM_NCHITTEST still enforces exact contour) and
            // tighten once when settled.
            if !renderer.is_layered() {
                if animating {
                    if last_input_rgn.w > 0.0 || last_input_rgn.h > 0.0 {
                        window.clear_input_region();
                        last_input_rgn = RectF::default();
                    }
                } else if needs_region_update(last_input_rgn, region, false) {
                    window.set_input_region(region);
                    last_input_rgn = region;
                }
            }
            let frame = GlassFrame {
                viewport_logical: (win_w, win_h),
                dpi_scale: window.dpi_scale(),
                body_rect: bb,
                paths: &paths,
                palette: *theme.palette(),
                edge: geom.edge,
                breath_color,
                breath_alpha: geom.breath_alpha.x,
                breath_band_px: breath_band_px(&geom),
                use_backdrop: has_initial_backdrop,
                compact: if compact_alpha > 0.01 || mini_blend > 0.01 {
                    Some(&compact)
                } else {
                    None
                },
                compact_alpha,
                mini_blend,
                expanded: if expanded_alpha > 0.01 {
                    Some(&expanded)
                } else {
                    None
                },
                expanded_alpha,
            };
            frames += 1;
            frames_since_trim = frames_since_trim.saturating_add(1);
            last_motion_frame = motion_frame;
            if let Err(err) = renderer.render_update(&frame, motion_frame, None) {
                warn!(%err, "render_frame error");
                dirty = true;
            } else {
                dirty = false;
            }
            // Prioritize gestures and springs. Steady animations use elapsed time.
            let interactive = animating
                || popups_animating
                || pointer_press.is_some()
                || compact_switch_at.is_some()
                || !nav_spring.is_at_rest()
                || !stock_subtab_spring.is_at_rest()
                || !stock_market_spring.is_at_rest()
                || !research_sec_spring.is_at_rest()
                || !clash_mode_spring.is_at_rest()
                || !cover_hover.is_at_rest();
            // GPU swap chains already block to hardware VSync in Present(1).
            // Never follow Present(1) with std::thread::sleep (15.6 ms Windows
            // timer granularity halves frame rate and introduces spring jitter).
            let elapsed = now.elapsed();
            if renderer.is_layered() {
                let period = if interactive {
                    interaction_period
                } else if mini_active {
                    let speed = (compact.anim_time_s * 2.).cos().abs();
                    Duration::from_millis((62. - 30. * speed) as u64)
                } else if geom.expanded {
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
                let speed = (compact.anim_time_s * 2.).cos().abs();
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
            let wait = if hover_enter_at.is_some()
                || hover_leave_at.is_some()
                || pointer_press.is_some()
            {
                16
            } else if fs_hidden {
                125
            } else if pet_active {
                24
            } else if capturing
                || geom.expanded
                || desktop_popups.as_ref().is_some_and(|p| p.has_windows())
            {
                40
            } else {
                85
            };
            IslandWindow::wait_for_input(wait);
        }
    }

    hotkeys.unregister_all(window.hwnd());
    stocks_worker.abort();
    weather_worker.abort();
    knowledge_sync.abort();
    notify_worker.abort();
    drop(media_tx);
    // An OS media session can stop responding while ending. It does not own persistent data.
    drop(media_worker);
    drop(capture_tx);
    let _ = capture_worker.join();
}

fn query_fund(
    rt: &tokio::runtime::Runtime,
    request_id: u64,
    query: String,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) {
    let tx = tx.clone();
    rt.spawn(async move {
        let outcome = resolve_and_fetch_nav(&query).await;
        let _ = tx.send(AsyncMsg::FundQuote(request_id, outcome));
    });
}

enum ControlCommand {
    SetConfigDir(PathBuf),
    Visible(bool),
    SetBrightness(u32),
    SetWifi(bool),
    SetBluetooth(bool),
    SetSysProxy(bool, u16),
    SetMode(&'static str),
    SetTun(bool),
    SelectNode(String, String),
    TestDelay(String),
}

fn short_clash_node(name: &str) -> &str {
    if let Some((_, rest)) = name.split_once('@') {
        rest.char_indices()
            .nth(5)
            .map_or(rest, |(idx, _)| &rest[..idx])
    } else {
        name
    }
}

fn fmt_speed_bps(bps: f64) -> String {
    let mut v = bps.max(0.0);
    for unit in ["B/s", "K/s", "M/s", "G/s"] {
        if v < 1024.0 || unit == "G/s" {
            return if unit == "B/s" || v >= 100.0 {
                format!("{}{unit}", v.round() as u64)
            } else {
                format!("{v:.1}{unit}")
            };
        }
        v /= 1024.0;
    }
    "0B/s".into()
}

fn run_controls_worker(
    mut config_dir: PathBuf,
    commands: std::sync::mpsc::Receiver<ControlCommand>,
    changes: &mpsc::UnboundedSender<AsyncMsg>,
) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut clash = ClashClient::new();
    let mut visible = false;
    let mut last_brightness_query: Option<Instant> = None;
    loop {
        let event = if visible {
            commands.recv_timeout(Duration::from_millis(1200))
        } else {
            commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match event {
            Ok(ControlCommand::SetConfigDir(dir)) => {
                config_dir = dir;
                clash = ClashClient::new();
            }
            Ok(ControlCommand::Visible(active)) => {
                visible = active;
                if !visible {
                    continue;
                }
                if last_brightness_query
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
                {
                    last_brightness_query = Some(Instant::now());
                    let _ = changes.send(AsyncMsg::Brightness(query_brightness()));
                }
                let _ = changes.send(AsyncMsg::Radios(query_radios()));
            }
            Ok(ControlCommand::SetBrightness(pct)) => {
                let _ = set_brightness(pct);
                if let Some(actual) = query_brightness() {
                    let _ = changes.send(AsyncMsg::Brightness(Some(actual)));
                }
            }
            Ok(ControlCommand::SetWifi(on)) => {
                let _ = set_wifi_enabled(on);
                std::thread::sleep(Duration::from_millis(350));
                let _ = changes.send(AsyncMsg::Radios(query_radios()));
            }
            Ok(ControlCommand::SetBluetooth(on)) => {
                let _ = set_bluetooth_enabled(on);
                std::thread::sleep(Duration::from_millis(350));
                let _ = changes.send(AsyncMsg::Radios(query_radios()));
            }
            Ok(ControlCommand::SetSysProxy(on, port)) => {
                let _ = write_sysproxy(on, port);
            }
            Ok(ControlCommand::SetMode(mode)) => {
                let _ = clash.set_mode(&config_dir, mode);
            }
            Ok(ControlCommand::SetTun(on)) => {
                let _ = clash.set_tun(&config_dir, on);
            }
            Ok(ControlCommand::SelectNode(group, node)) => {
                let _ = clash.select_node(&config_dir, &group, &node);
            }
            Ok(ControlCommand::TestDelay(node)) => {
                let delay = clash.test_delay(&config_dir, &node);
                let _ = changes.send(AsyncMsg::ClashDelay(node, delay));
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if visible
            && changes
                .send(AsyncMsg::Clash(clash.poll(&config_dir)))
                .is_err()
        {
            return;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayTarget {
    Compact,
    Expanded,
}

struct PointerPress {
    at: Instant,
    screen: PointF,
    offset: PointF,
    dpi: f32,
    foreground: isize,
    play: Option<(PlayTarget, String, String)>,
    no_drag: bool,
}

impl PointerPress {
    fn compact_play(&self)->bool{
        matches!(&self.play,Some((PlayTarget::Compact,_,_)))
    }
    fn moved(&self, screen: PointF) -> bool {
        (screen.x - self.screen.x).hypot(screen.y - self.screen.y) >= DRAG_SLOP * self.dpi
    }

    fn is_held(&self, button_down: bool, foreground: isize) -> bool {
        button_down && foreground == self.foreground
    }

    fn can_start_drag(&self, screen: PointF, held: bool) -> bool {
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
    ) -> Option<MediaCommand> {
        let (target, pressed_app, pressed_title) = self.play?;
        (release == Some(target)
            && !pressed_app.is_empty()
            && pressed_app == app
            && pressed_title == title)
            .then_some(MediaCommand::PlayPause {
                app: pressed_app,
                title: pressed_title,
            })
    }
}

#[cfg(test)]
mod pointer_tests {
    use super::*;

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
            Some(MediaCommand::PlayPause { app, title }) if app == "app" && title == "song")
        );
    }
}

fn update_compact_hover(
    compact: &mut CompactRenderState,
    local: &IslandGeometry,
    point: PointF,
    enter: &mut Option<Instant>,
    now: Instant,
) {
    if compact.in_play_zone(body_bounds(local), local.edge, point) {
        *enter = None;
    } else {
        enter.get_or_insert(now);
    }
}

fn play_target(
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

enum MediaCommand {
    Timeline(bool),
    Priority(Vec<String>),
    Seek { app: String, title: String, ratio: f64 },
    Previous { app: String, title: String },
    PlayPause { app: String, title: String },
    Next { app: String, title: String },
}

fn run_media_worker(
    mut priority: Vec<String>,
    commands: std::sync::mpsc::Receiver<MediaCommand>,
    changes: &mpsc::UnboundedSender<AsyncMsg>,
) {
    use std::sync::mpsc::RecvTimeoutError;
    let media = MediaController::default();
    let mut poll_interval = Duration::from_millis(180);
    let mut timeline_visible = true;
    loop {
        match commands.recv_timeout(poll_interval) {
            Ok(MediaCommand::Timeline(visible)) => timeline_visible = visible,
            Ok(MediaCommand::Priority(next)) => priority = next,
            Ok(MediaCommand::Seek { app, title, ratio }) => {
                let _ = media.seek(&priority, &app, &title, ratio);
            }
            Ok(MediaCommand::Previous { app, title }) => {
                let _ = media.skip_for(&priority, &app, &title, false);
            }
            Ok(MediaCommand::PlayPause { app, title }) => {
                let _ = media.play_pause_for(&priority, &app, &title);
            }
            Ok(MediaCommand::Next { app, title }) => {
                let _ = media.skip_for(&priority, &app, &title, true);
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let state = media
            .poll_for_display(&priority, timeline_visible)
            .unwrap_or_default();
        // Keep active playback and direct transport commands responsive.
        // Idle SMTC scans also enumerate every WASAPI audio session.
        poll_interval = Duration::from_millis(if state.playing { 250 } else { 650 });
        if changes.send(AsyncMsg::Media(state)).is_err() {
            return;
        }
    }
}

fn spawn_translation(
    rt: &tokio::runtime::Runtime,
    config: &Config,
    text: String,
    expanded: &mut ExpandedRenderState,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) {
    if expanded.translate.busy || text.trim().is_empty() {
        return;
    }
    expanded.translate.source_text = text.clone();
    expanded.translate.can_copy = false;
    let (cfg, label) = match translation::resolve(config) {
        Ok((cfg, label)) if !cfg.api_key.is_empty() => (cfg, label),
        Ok(_) => {
            expanded.translate.result_text = "请为当前翻译接口配置 API Key".into();
            return;
        }
        Err(error) => {
            expanded.translate.result_text = error;
            return;
        }
    };
    expanded.translate.platform_label = label;
    expanded.translate.target_lang.clone_from(&cfg.target_lang);
    expanded.translate.busy = true;
    expanded.translate.result_text = "正在翻译…".into();
    let tx = tx.clone();
    rt.spawn(async move {
        let res = match TranslateService::new() {
            Ok(svc) => svc.translate(&cfg, &text).await.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let _ = tx.send(AsyncMsg::Translated(res));
    });
}

fn cycle_compact_view(current: CompactViewMode, forward: bool) -> CompactViewMode {
    const ORDER: [CompactViewMode; 3] = [
        CompactViewMode::Clock,
        CompactViewMode::Pet,
        CompactViewMode::Media,
    ];
    let idx = ORDER.iter().position(|&m| m == current).unwrap_or(0);
    let next = if forward {
        (idx + 1) % ORDER.len()
    } else {
        (idx + ORDER.len() - 1) % ORDER.len()
    };
    ORDER[next]
}

fn spawn_notifications(
    rt: &tokio::runtime::Runtime,
    config: &Config,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) -> tokio::task::JoinHandle<()> {
    let modules = extract_string_list(config, "notify.modules");
    let mut notify_apps = extract_toast_apps(config);
    notify_apps.retain(|_, app| modules.contains(&app.kind));
    let mut flash_apps = extract_flash_processes(config);
    flash_apps.retain(|_, app| modules.contains(&app.kind));
    let flash_apps = Arc::new(flash_apps);
    let dsh = (config.get_bool("dsh.enabled").unwrap_or(true)
        && modules.iter().any(|kind| kind == "dsh"))
    .then(|| {
        let path = notifications::dsh_sessions_dir(config)?;
        let length = config
            .get_u64("dsh.body_chars")
            .unwrap_or(120)
            .clamp(1, 2000);
        Some(wisland_services::dsh::DshWatcher::new(
            path,
            length as usize,
        ))
    })
    .flatten();
    {
        let tx = tx.clone();
        rt.spawn(async move {
            let mut poller = (!notify_apps.is_empty()).then(|| WpnDbPoller::new(notify_apps));
            if poller.is_none() && dsh.is_none() && flash_apps.is_empty() {
                return;
            }
            let mut dsh = dsh;
            let mut first_scan = true;
            let mut visible_popups: std::collections::HashSet<isize> =
                std::collections::HashSet::new();
            let mut popup_last: BTreeMap<String, Instant> = BTreeMap::new();
            loop {
                let flash_map = flash_apps.clone();
                let prev_popups = visible_popups;
                let Ok((returned, watcher, mut notes, cur_popups)) =
                    tokio::task::spawn_blocking(move || {
                        let mut notes = poller.as_mut().map(WpnDbPoller::poll).unwrap_or_default();
                        let cur_list = if flash_map.is_empty() {
                            Vec::new()
                        } else {
                            scan_notify_popups()
                        };
                        let cur_set: std::collections::HashSet<isize> =
                            cur_list.iter().map(|(h, _)| *h).collect();
                        if !first_scan && !cur_list.is_empty() && !cursor_in_system_tray() {
                            let ts = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs_f64();
                            for (hwnd, exe) in cur_list {
                                if !prev_popups.contains(&hwnd)
                                    && let Some(app) = flash_map.get(&exe)
                                {
                                    notes.push(NotificationItem {
                                        id: 0,
                                        kind: app.kind.clone(),
                                        name: app.name.clone(),
                                        sender: String::new(),
                                        body: String::new(),
                                        app_id: exe,
                                        timestamp: ts,
                                    });
                                }
                            }
                        }
                        if let Some(watcher) = &mut dsh {
                            if first_scan {
                                let _ = watcher.prime();
                            } else if let Ok(replies) = watcher.scan() {
                                notes.extend(replies.into_iter().map(|reply| NotificationItem {
                                    id: 0,
                                    kind: "dsh".into(),
                                    name: "DeepSeek".into(),
                                    sender: reply.title,
                                    body: reply.body,
                                    app_id: reply.session_id,
                                    timestamp: reply.timestamp,
                                }));
                            }
                        }
                        (poller, dsh, notes, cur_set)
                    })
                    .await
                else {
                    break;
                };
                poller = returned;
                dsh = watcher;
                visible_popups = cur_popups;
                first_scan = false;
                let now_p = Instant::now();
                notes.retain(|n| {
                    if n.id != 0 || n.kind == "dsh" {
                        return true;
                    }
                    let deduped = popup_last
                        .get(&n.kind)
                        .is_some_and(|prev| {
                            now_p.duration_since(*prev) < Duration::from_millis(1500)
                        });
                    if !deduped {
                        popup_last.insert(n.kind.clone(), now_p);
                    }
                    !deduped
                });
                if !notes.is_empty() && tx.send(AsyncMsg::Notifications(notes)).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
        })
    }
}

fn configured_lyrics(config: &Config) -> Option<Arc<LyricsService>> {
    config.get_bool("media.lyrics").unwrap_or(true).then(|| {
        Arc::new(LyricsService::configured(
            config
                .get_str("media.lyrics_sources")
                .unwrap_or("kugou,netease,lrclib")
                .split(','),
            config
                .get_str("media.lyrics_custom_url")
                .unwrap_or_default(),
        ))
    })
}

fn spawn_stocks(
    rt: &tokio::runtime::Runtime,
    config: &Config,
    enabled: bool,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) -> tokio::task::JoinHandle<()> {
    let watchlist = extract_string_list(&config, "stocks.watchlist");
    let interval_s = config.get_u64("stocks.interval").unwrap_or(5).max(2);
    let settings = config.clone();
    let tx = tx.clone();
    rt.spawn(async move {
        if !enabled || watchlist.is_empty() {
            return;
        }
        let Ok(svc) = StockService::new() else { return };
        let alert_path = PathBuf::from("data/stock_alerts.json");
        let mut history = stock_alerts::AlertHistory::read(&alert_path)
            .inspect_err(|error| warn!(%error, "could not read stock alerts"))
            .ok();
        loop {
            let clock = chrono::Utc::now();
            if let Ok(quotes) = svc.fetch_quotes(&watchlist).await {
                let alerts = if let Some(history) = &mut history {
                    let alerts = history.evaluate(&quotes, &settings, clock);
                    if let Err(error) = history.persist(&alert_path) {
                        warn!(%error, "could not save stock alerts");
                    }
                    alerts
                } else {
                    Vec::new()
                };
                let rows = quotes
                    .into_iter()
                    .map(|q| StockRowView {
                        code: q.code,
                        sym: q.sym,
                        name: q.name,
                        market: q.market,
                        price: if q.price < 10.0 {
                            format!("{:.3}", q.price)
                        } else {
                            format!("{:.2}", q.price)
                        },
                        prev_close: q.prev_close as f32,
                        pct_text: format!("{:+.2}%", q.pct),
                        is_up: q.pct >= 0.0,
                    })
                    .collect();
                let statuses = [
                    format!("A股 · {}", stock_alerts::market_status("a", clock)),
                    format!("港股 · {}", stock_alerts::market_status("hk", clock)),
                    format!("美股 · {}", stock_alerts::market_status("us", clock)),
                ];
                let _ = tx.send(AsyncMsg::Stocks(rows, alerts, statuses));
            }
            let trading = ["a", "hk", "us"]
                .into_iter()
                .any(|market| stock_alerts::active_day(market, clock).is_some());
            tokio::time::sleep(Duration::from_secs(if trading {
                interval_s
            } else {
                interval_s.max(60)
            }))
            .await;
        }
    })
}

fn sync_clipboard_views(
    store: &ClipboardStore,
    clip_path: &std::path::Path,
    expanded: &mut ExpandedRenderState,
) {
    let mut items: Vec<_> = store.items().iter().collect();
    items.sort_by_key(|item| !item.pinned);
    expanded.clipboard_cards = items
        .into_iter()
        .map(|item| {
            let is_image = item.kind == "image";
            let resolved_image = if is_image {
                let orig = std::path::Path::new(&item.image_path);
                let local = clip_path
                    .parent()
                    .zip(orig.file_name())
                    .map(|(p, name)| p.join("clips").join(name))
                    .filter(|p| p.is_file());
                local
                    .as_deref()
                    .unwrap_or(orig)
                    .to_string_lossy()
                    .into_owned()
            } else {
                String::new()
            };
            let preview = if is_image {
                String::new()
            } else {
                item.text
                    .split_whitespace()
                    .flat_map(|word| std::iter::once(' ').chain(word.chars()))
                    .skip(1)
                    .take(400)
                    .collect()
            };
            let time_label = chrono::DateTime::from_timestamp(item.time as i64, 0)
                .map(|dt| dt.with_timezone(&Local).format("%H:%M").to_string())
                .unwrap_or_default();
            ClipboardCardView {
                id: item.id.clone(),
                preview,
                is_image,
                image_path: resolved_image,
                pinned: item.pinned,
                time_label,
            }
        })
        .collect();
}

fn sync_knowledge_views(store: &KnowledgeStore, expanded: &mut ExpandedRenderState) {
    let kind_filter = match expanded.knowledge_filter.as_str() {
        "图片" => Some("image"),
        "文档" => Some("document"),
        "文字" => Some("text"),
        "音频" => Some("audio"),
        "视频" => Some("video"),
        _ => None,
    };
    let removed = expanded.knowledge_filter == "回收站";
    let page = match store.card_page(
        &expanded.knowledge_query,
        kind_filter,
        removed,
        expanded.knowledge_offset,
    ) {
        Ok(tasks) => tasks,
        Err(error) => {
            warn!(%error, "could not query knowledge cards");
            return;
        }
    };
    expanded.knowledge_offset = page.offset;
    expanded.knowledge_total = page.total;
    expanded.knowledge_cards = page.cards
        .into_iter()
        .map(|t| {
            let state = t.state;
            let tone = match state {
                TaskState::Done => CardTone::Success,
                TaskState::Remote | TaskState::Received => CardTone::Accent,
                TaskState::Failed | TaskState::Conflict => CardTone::Danger,
                _ => CardTone::Neutral,
            };
            let preview_src = if !t.error.is_empty() { &t.error } else { &t.preview };
            let mut tags = t.user_tags;
            for tag in t.ai_tags.into_iter().take(5) {
                if !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
            KnowledgeCardView {
                id: t.id,
                image_path: (t.kind == "image").then(|| t.path.to_string_lossy().into_owned()),
                title: if let Some(title) = t.title.filter(|s| !s.trim().is_empty()) {
                    title
                } else if t.kind == "image" && t.name.split('.').next().is_some_and(|s|
                    s.len() >= 24 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
                    "图片素材".into()
                } else if t.name.is_empty() {
                    "未命名材料".into()
                } else {
                    t.name
                },
                preview: preview_src.chars().take(44).collect(),
                kind_label: if t.kind == "image" { "图片".into() } else { t.kind },
                state_label: if removed {
                    "右键恢复"
                } else if t.disposition == "local" && t.cancel_pending {
                    "待云端取消"
                } else if t.disposition == "local" {
                    "已保存在本机"
                } else {
                    state.label()
                }
                .into(),
                state_tone: tone,
                tags,
            }
        })
        .collect();
}

async fn check_knowledge_health(config: &Config) -> String {
    let address = knowledge_capture::endpoint(config);
    let token = config.get_str("knowledge.token").unwrap_or_default().trim();
    if address.is_empty() || token.is_empty() {
        return "请填写服务器地址和访问令牌".into();
    }
    let Ok(client) = wisland_knowledge::client::KnowledgeHttpClient::new(&address, token) else {
        return "服务器地址无效".into();
    };
    match tokio::time::timeout(Duration::from_secs(10), client.health()).await {
        Ok(Ok(health)) if matches!(health.api_version, 3 | 4) => {
            let mode = if config.get_bool("knowledge.ssh_enabled") == Some(true) { "SSH" } else { "直连" };
            let vault = PathBuf::from(expand_env_vars(config.get_str("knowledge.vault").unwrap_or_default()));
            let status = if vault.join(".obsidian").is_dir() { "已找到仓库" } else { "请选择 Obsidian 仓库" };
            format!("{mode} · API v{} · {status}", health.api_version)
        }
        Ok(Ok(_)) => "服务版本不匹配".into(),
        _ => "连接失败，请检查地址、令牌和 SSH 隧道".into(),
    }
}

fn use_composition_default(config: &Config) -> bool {
    std::env::args().any(|arg| arg == "--gpu")
        || config.get_str("island.renderer").unwrap_or("auto") != "software"
}

fn viewport_size(edge: Edge, scale: f32, large: bool) -> (f32, f32) {
    // Fixed margins cover the shadow and both edge fillets, even at half scale.
    // Leave space for the overshoot of a spring opening from the mini state.
    if large {
        ((EXP_W + 66.) * scale + 56., (400. + 60.) * scale + 110.)
    } else if edge.is_horizontal() {
        // The origin along the edge stays fixed while opening and closing.
        ((EXP_W + 66.) * scale + 56., (86. * scale + 32.).max(128.))
    } else {
        ((100. * scale + 36.).max(128.), (400. + 60.) * scale + 110.)
    }
}

fn select_market(data: &mut wisland_render::M4PagesData, market: usize) {
    data.stock_market = market;
    data.stock_selected = None;
    data.stock_minute_points.clear();
    data.stock_minute_loading = false;
    data.stock_status.clear();
}

fn on_tab_strip(tabs: &[RectF], point: PointF) -> bool {
    let (Some(first), Some(last)) = (tabs.first(), tabs.last()) else { return false };
    (first.x..=last.x + last.w).contains(&point.x)
        && (first.y..=first.y + first.h).contains(&point.y)
}

fn wheel_steps(remainder: &mut f32, delta: f32) -> isize {
    if remainder.signum() != delta.signum() {
        *remainder = 0.0;
    }
    *remainder += delta;
    let steps = remainder.trunc();
    *remainder -= steps;
    steps as isize
}

fn wheel_index(count: usize, index: usize, steps: isize) -> Option<usize> {
    let next = index
        .saturating_add_signed(steps.saturating_neg())
        .min(count.checked_sub(1)?);
    (next != index).then_some(next)
}

fn wheel_tab(tabs: &[PageKey], current: PageKey, steps: isize) -> Option<PageKey> {
    let index = tabs.iter().position(|tab| *tab == current)?;
    Some(tabs[wheel_index(tabs.len(), index, steps)?])
}

fn compact_view(value: &str) -> CompactViewMode {
    match value {
        "pet" => CompactViewMode::Pet,
        "media" | "music" => CompactViewMode::Media,
        _ => CompactViewMode::Clock,
    }
}

struct TabDragState {
    key: PageKey,
    press_x: f32,
    offset_x: f32,
    active: bool,
    start_order: Vec<PageKey>,
}

fn save_tab_order(config: &mut Config, config_path: &std::path::Path, visible: &[PageKey]) {
    let mut order: Vec<serde_json::Value> = visible
        .iter()
        .map(|p| serde_json::Value::String(p.as_str().to_owned()))
        .collect();
    for existing in extract_string_list(config, "island.tab_order") {
        if !visible.iter().any(|p| p.as_str() == existing) {
            order.push(serde_json::Value::String(existing));
        }
    }
    config.set("island.tab_order", serde_json::Value::Array(order));
    let _ = config.save(config_path);
}

fn sync_tabs(config: &Config, expanded: &mut ExpandedRenderState) {
    let hidden = extract_string_list(config, "island.hidden_tabs");
    let order = extract_string_list(config, "island.tab_order");
    let mut result = Vec::new();
    for page in order
        .iter()
        .filter_map(|key| PageKey::ALL.into_iter().find(|page| page.as_str() == key))
        .chain(PageKey::ALL)
    {
        if !result.contains(&page)
            && (matches!(page, PageKey::Home | PageKey::Messages)
                || !hidden.iter().any(|key| key == page.as_str()))
        {
            result.push(page);
        }
    }
    expanded.visible_tabs = result;
    if !expanded.visible_tabs.contains(&expanded.active_tab) {
        expanded.active_tab = PageKey::Home;
    }
}

fn sync_message_modules(
    config: &Config,
    expanded: &mut ExpandedRenderState,
    compact: &mut CompactRenderState,
    module_ids: &mut Vec<String>,
    previews: &mut Vec<String>,
) {
    *previews = extract_string_list(config, "notify.body_preview");
    *module_ids = extract_string_list(config, "notify.modules");
    if config.get_bool("dsh.enabled") == Some(false) {
        module_ids.retain(|kind| kind != "dsh");
    }
    let old = std::mem::take(&mut expanded.m4.msg_counts);
    expanded.m4.msg_counts = settings_input::MESSAGE_MODULES
        .iter()
        .filter(|(key, _)| module_ids.iter().any(|kind| kind == key))
        .map(|&(key, label)| {
            (
                key.into(),
                label.into(),
                old.iter()
                    .find(|(kind, _, _)| kind == key)
                    .map_or(0, |(_, _, count)| *count),
            )
        })
        .collect();
    expanded.msg_badge_count = expanded
        .m4
        .msg_counts
        .iter()
        .map(|(_, _, count)| count)
        .sum();
    compact.badges.retain(|kind| module_ids.contains(kind));
}

fn extract_string_list(config: &Config, path: &str) -> Vec<String> {
    config
        .get(path)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn clear_unread_kind(
    expanded: &mut ExpandedRenderState,
    compact: &mut CompactRenderState,
    kind: &str,
) -> bool {
    let mut cleared = false;
    if let Some((_, _, count)) = expanded
        .m4
        .msg_counts
        .iter_mut()
        .find(|(key, _, _)| key == kind)
        && *count > 0
    {
        *count = 0;
        cleared = true;
    }
    let before = compact.badges.len();
    compact.badges.retain(|key| key != kind);
    cleared |= compact.badges.len() != before;
    expanded.msg_badge_count = expanded
        .m4
        .msg_counts
        .iter()
        .map(|(_, _, count)| count)
        .sum();
    cleared
}

fn activation_task(config: &Config, kind: &str) -> impl FnOnce() -> bool + Send + 'static {
    // A worker receives only the launch settings, never the notification text.
    let configured = config
        .get_str(&format!("notify.open.{kind}"))
        .unwrap_or_default();
    let candidates: &[&str] = match kind {
        "qq" => &["qq.exe"],
        "wechat" => &["weixin.exe", "wechat.exe"],
        "mail" => &["thunderbird.exe", "olk.exe", "outlook.exe", "hxoutlook.exe"],
        "feishu" => &["feishu.exe", "lark.exe"],
        "dingtalk" => &["dingtalk.exe"],
        "dsh" => &["deepseek.exe"],
        _ => &[],
    };
    let mut hotkey: Option<String> = None;
    if let Some(map) = config.get("apps.restore_hotkey").and_then(|v| v.as_object()) {
        for exe in candidates {
            if let Some(hk) = map.get(*exe).and_then(|v| v.as_str())
                && !hk.trim().is_empty()
            {
                hotkey = Some(hk.to_owned());
                break;
            }
        }
    }
    if hotkey.is_none() {
        hotkey = match kind {
            "wechat" => Some("Ctrl+Alt+W".into()),
            "qq" => Some("Ctrl+Alt+Z".into()),
            _ => None,
        };
    }
    let configured = configured.to_owned();
    move || open_or_focus_app(&configured, candidates, hotkey.as_deref())
}

fn extract_flash_processes(config: &Config) -> BTreeMap<String, ToastApp> {
    let mut out = BTreeMap::new();
    for (exe, kind, name) in [
        ("qq.exe", "qq", "QQ"),
        ("weixin.exe", "wechat", "微信"),
        ("wechat.exe", "wechat", "微信"),
        ("thunderbird.exe", "mail", "邮件"),
        ("hxoutlook.exe", "mail", "邮件"),
        ("olk.exe", "mail", "邮件"),
        ("outlook.exe", "mail", "邮件"),
        ("feishu.exe", "feishu", "飞书"),
        ("lark.exe", "feishu", "飞书"),
        ("dingtalk.exe", "dingtalk", "钉钉"),
    ] {
        out.insert(
            exe.to_owned(),
            ToastApp {
                kind: kind.to_owned(),
                name: name.to_owned(),
            },
        );
    }
    if let Some(map) = config
        .get("notify.flash_processes")
        .and_then(|v| v.as_object())
    {
        for (exe, val) in map {
            let kind = val
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("other")
                .to_owned();
            let name = val
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(exe)
                .to_owned();
            out.insert(exe.to_ascii_lowercase(), ToastApp { kind, name });
        }
    }
    out
}

fn extract_toast_apps(config: &Config) -> BTreeMap<String, ToastApp> {
    let mut out = BTreeMap::new();
    if let Some(map) = config.get("notify.toast_apps").and_then(|v| v.as_object()) {
        for (app_id, val) in map {
            let kind = val
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("other")
                .to_owned();
            let name = val
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(app_id)
                .to_owned();
            out.insert(app_id.clone(), ToastApp { name, kind });
        }
    }
    out
}

// Target a whole number of display refreshes per interaction frame. For
// example 165 Hz uses two refreshes, while 120 Hz uses one. Idle stays separate.
fn animation_period(refresh_hz: u32) -> Duration {
    let hz = if (24..=1000).contains(&refresh_hz) { refresh_hz } else { 60 };
    Duration::from_secs_f64(f64::from(hz.div_ceil(120)) / f64::from(hz))
}

#[cfg(test)]
fn glint_region(body: RectF, edge: Edge, mini: bool) -> RectF {
    let mut r = RectF { x: body.x - 18., y: body.y - 18., w: body.w + 36., h: body.h + 36. };
    if !mini {
        match edge {
            Edge::Top => { r.y = body.y + body.h - 14.; r.h = 28.; }
            Edge::Bottom => { r.y = body.y - 14.; r.h = 28.; }
            Edge::Left => { r.x = body.x + body.w - 14.; r.w = 28.; }
            Edge::Right => { r.x = body.x - 14.; r.w = 28.; }
        }
    }
    r
}

fn needs_region_update(old: RectF, next: RectF, moving: bool) -> bool {
    // The native region extends 20 DIP beyond these bounds. Keep at least
    // 10 DIP for the outer shadow, then tighten only on the settling frame.
    let growth = [
        old.x - next.x,
        old.y - next.y,
        next.x + next.w - old.x - old.w,
        next.y + next.h - old.y - old.h,
    ];
    growth.into_iter().any(|d| d > 10. || (!moving && d.abs() > 3.))
}

fn body_bounds(geom: &IslandGeometry) -> RectF {
    RectF {
        x: geom.cx.x - geom.w.x / 2.0,
        y: geom.cy.x - geom.h.x / 2.0,
        w: geom.w.x,
        h: geom.h.x,
    }
}

fn breath_band_px(geom: &IslandGeometry) -> f32 {
    let depth = if geom.edge.is_horizontal() {
        geom.h.x
    } else {
        geom.w.x
    };
    (depth * BREATH_BAND.0).clamp(BREATH_BAND.1, BREATH_BAND.2)
}

fn default_tray_items() -> Vec<TrayMenuItem> {
    vec![
        TrayMenuItem::Command {
            id: CMD_SETTINGS,
            label: "设置".into(),
        },
        TrayMenuItem::Command {
            id: CMD_TOGGLE_EXPAND,
            label: "展开 / 收起".into(),
        },
        TrayMenuItem::Command {
            id: CMD_TOGGLE_PASSTHROUGH,
            label: "切换穿透模式".into(),
        },
        TrayMenuItem::Separator,
        TrayMenuItem::Command {
            id: CMD_THEME_AUTO,
            label: "主题：跟随背景自动".into(),
        },
        TrayMenuItem::Command {
            id: CMD_THEME_LIGHT,
            label: "主题：浅色毛玻璃".into(),
        },
        TrayMenuItem::Command {
            id: CMD_THEME_DARK,
            label: "主题：深色毛玻璃".into(),
        },
        TrayMenuItem::Command {
            id: CMD_THEME_ROUGE,
            label: "主题：胭脂撞色".into(),
        },
        TrayMenuItem::Command {
            id: CMD_THEME_SKY,
            label: "主题：晴空渐变".into(),
        },
        TrayMenuItem::Separator,
        TrayMenuItem::Command {
            id: CMD_EXIT,
            label: "退出 Wisland".into(),
        },
    ]
}
