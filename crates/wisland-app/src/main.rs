#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backdrop;
mod bilibili_bridge;
mod composition;
mod config_sync;
mod diagnostics;
mod frame_loop;
mod funds;
mod home_state;
mod input;
mod input_controls;
mod input_inline;
mod input_tray;
mod knowledge_capture;
mod notifications;
mod placement;
mod plugin_runtime;
mod plugins;
mod research;
mod resources;
mod settings_input;
mod settings_panel;
mod stock_alerts;
mod translation;
mod weather_ui;
mod workers;

use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use config_sync::{
    animation_period, body_bounds, breath_band_px, default_tray_items, extract_flash_processes,
    extract_string_list, secondary_surface, sync_clipboard_views,
    sync_message_modules, sync_tabs, use_composition_default, viewport_size,
};
use frame_loop::AppState;
use input::{
    HOTKEY_CLIPBOARD_ID, HOTKEY_KNOWLEDGE_ID, HOTKEY_TOGGLE_ID, HOTKEY_TRANSLATE_ID, PointerPress,
    TabDragState, compact_view, page_content_height,
};
use knowledge_capture::sync_queue;
use placement::Placement;
use settings_panel::SettingsPanel;
use tokio::sync::mpsc;
use tracing::{info, warn};
use wisland_core::config::Config;
use wisland_core::shape::{Edge, PointF};
use wisland_core::state::{IslandGeometry, WIN_H, WIN_W};
use wisland_core::theme::{ThemeMode, ThemeState, kind_light_color};
use wisland_render::{
    CompactRenderState, ExpandedRenderState, GlassFrame, GpuPreference, LiquidGlassRenderer,
    PageKey, WeatherPageView,
};
use wisland_services::fund_workflows::{PublishedNav, valid_code};
use wisland_services::lyrics::{LyricsTrack, TrackKey};
use wisland_win32::{
    AudioEndpoint, ClashSnapshot, ClipboardStore, DirectCompositionHost, HotkeyManager,
    IslandInstance, IslandWindow, TrayIcon, attach_parent_console, clipboard_sequence,
    enable_per_monitor_dpi, process_working_set_mb,
};
use workers::{
    AsyncMsg, query_fund, run_media_worker,
    spawn_notifications, spawn_stocks, PageWake,
};

fn application_dir(exe: &std::path::Path) -> Option<&std::path::Path> {
    let parent = exe.parent()?;
    Some(parent.ancestors().find(|p| p.join("CUSTOM_BUILD").is_file()).unwrap_or(parent))
}

#[test]
fn portable_data_follows_executable_or_custom_build_root() {
    let root = std::env::temp_dir().join(format!("wisland-root-{}", uuid::Uuid::new_v4()));
    let exe = root.join("bin/wisland-app.exe");
    assert_eq!(application_dir(&exe), exe.parent());
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("CUSTOM_BUILD"), []).unwrap();
    assert_eq!(application_dir(&exe), Some(root.as_path()));
    std::fs::remove_dir_all(root).unwrap();
}

fn main() {
    let t_start = Instant::now();
    enable_per_monitor_dpi();
    // If launched by the self-updater, wait for the previous process to exit cleanly
    // so it releases the single-instance lock and unlocks `wisland-app.exe.old`.
    let mut args = std::env::args().skip(1);
    let mut wait_pid: Option<u32> = None;
    while let Some(arg) = args.next() {
        if arg == "--wait-pid" {
            wait_pid = args.next().and_then(|s| s.parse::<u32>().ok());
        } else if let Some(val) = arg.strip_prefix("--wait-pid=") {
            wait_pid = val.parse::<u32>().ok();
        }
    }
    if let Some(pid) = wait_pid {
        wisland_win32::wait_for_process_exit(pid, 8_000);
    }
    wisland_services::updater::cleanup_old_update_artifacts();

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

    // Shortcuts, Run keys and the updater can all supply different working directories.
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(root) = application_dir(&exe) else { return };
    if let Err(error) = std::env::set_current_dir(root) {
        eprintln!("could not select Wisland application directory: {error}");
        return;
    }
    let app_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    diagnostics::init_logging(&app_dir, benchmark_mode || profile_time.is_some());
    diagnostics::install_panic_hook(app_dir);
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
    let config = match Config::read(&config_path) {
        Ok(config) => config,
        Err(wisland_core::config::ConfigError::Io(e))
            if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(error) => {
            warn!(%error, "unreadable config, keeping original file");
            wisland_win32::view_text(0, "无法读取配置", &format!(
                "已保留原文件，本次暂用默认设置。请修复 config.json 后重新加载配置。\n{error}"
            ));
            Config::default()
        }
    };
    let isl_cfg = config.island();

    let scale = (isl_cfg.scale as f32).clamp(0.5, 2.5);
    let edge = isl_cfg.edge;
    let (win_w, win_h) = if use_composition_default(&config) {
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
    let preference = config.get_str("island.renderer").unwrap_or("auto");
    let force_gpu = std::env::args().any(|arg| arg == "--gpu");
    let gpu_pref = if preference == "warp" && !force_gpu {
        GpuPreference::Software
    } else if isl_cfg
        .gpu_preference
        .eq_ignore_ascii_case("high_performance")
    {
        GpuPreference::HighPerformance
    } else if isl_cfg.gpu_preference.eq_ignore_ascii_case("low_power") {
        GpuPreference::LowPower
    } else {
        GpuPreference::Auto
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
            let expanded = isl_cfg.expand_mode == "always";
            let (w, h) = if expanded {
                (w, h)
            } else {
                composition::Buffer::compact((w, h), edge, scale, window.dpi_scale()).size
            };
            let renderer = unsafe {
                LiquidGlassRenderer::new_for_composition_visual(
                    host.visual_ptr(),
                    w,
                    h,
                    gpu_pref,
                    &isl_cfg.font_family,
                )?
            };
            let surface = composition::Composition::new(host, expanded, t_start, gpu_pref);
            (Some(surface), renderer)
        } else {
            let renderer =
                LiquidGlassRenderer::new_layered(window.hwnd(), w, h, &isl_cfg.font_family)?;
            (None, renderer)
        };
        Ok((window, host, renderer))
    };
    let use_composition = force_gpu || preference != "software";
    let (window, composition, mut renderer) = match create(use_composition) {
        Err(error) if !force_gpu && preference == "auto" => {
            warn!(%error, "default renderer unavailable, trying alternate backend");
            create(false)
        }
        result => result,
    }
    .expect("failed to initialize island window and renderer");
    let excluded = window.set_exclude_from_capture(isl_cfg.exclude_from_capture)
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
    let mut plugins = plugins::PluginManager::with_default_plugins();
    let init_plugin_effects = plugins.init_all(0.0, &config);
    expanded.plugin_tabs = plugins.tab_infos();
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
    plugins.sync_active_view(&mut expanded);
    translation::sync_view(&config, &mut expanded.translate);
    expanded.home.launcher = home_state::extract_home_launchers(&config);
    expanded.home.pinned = isl_cfg.expand_mode == "always";
    expanded.home.passthrough = isl_cfg.passthrough;
    if !benchmark_mode && !config.get_bool("island.onboarding_done").unwrap_or(false) {
        expanded.onboarding_step = Some(0);
    }
    let launcher_icons_pending = true;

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
    let mut last_input_rgn = config_sync::InputRegion::default();
    last_input_rgn.sync(&window, &initial_geometry, &paths, renderer.is_layered(), false);
    let first_frame = GlassFrame {
        viewport_logical: (win_w, win_h),
        dpi_scale: dpi,
        body_rect: initial_body,
        paths: &paths,
        palette: isl_cfg.island_palette(theme.palette()),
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
    if let Some(surface) = &composition {
        surface.render(&mut renderer, &first_frame, (phys_w, phys_h), scale)
    } else {
        renderer.render_frame(&first_frame)
    }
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
    let (tx, rx) = mpsc::unbounded_channel::<AsyncMsg>();

    let clash_snapshot = ClashSnapshot::default();

    let bilibili_bridge = bilibili_bridge::spawn_bilibili_bridge(
        &rt,
        config.get_bool("media.bilibili_bridge").unwrap_or(true),
        &tx,
    );
    let bilibili_cache: Option<bilibili_bridge::BilibiliPayload> = None;
    let stocks_wake = Arc::new(PageWake::default());
    let stocks_worker = spawn_stocks(
        &rt,
        &config,
        expanded.visible_tabs.contains(&PageKey::Stocks),
        &stocks_wake,
        &tx,
    );
    let weather_cities = weather_ui::cities(&config);
    let weather_data: Vec<Option<WeatherPageView>> = vec![None; weather_cities.len()];
    let weather_selected = 0;
    let weather_pending_selection = None;
    let weather_generation = 0;
    let weather_wake = Arc::new(PageWake::default());
    let weather_worker = rt.spawn(weather_ui::run_weather_worker(
        weather_wake.clone(),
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
    let fund_code = config
        .get_str("stocks.fund_code")
        .unwrap_or_default()
        .to_owned();
    let mut fund_request_id: u64 = 0;
    let minute_request_id: u64 = 0;
    let fund_quote: Option<PublishedNav> = None;
    let simulation_request_id = 0;
    let research_report: Option<String> = None;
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

    let audio = AudioEndpoint::default();
    let lyrics_job: Option<tokio::task::JoinHandle<()>> = None;
    let lyrics_track: Option<Arc<LyricsTrack>> = None;
    let lyric_key: Option<TrackKey> = None;
    let lyric_generation = 0u64;
    let retry_lyrics = Instant::now();
    let line_index = None;
    let (media_tx, media_rx) = std::sync::mpsc::channel();
    let media_tx = Arc::new(media_tx);
    let timeline_visible = true;
    let media_worker = {
        let wake = Arc::downgrade(&media_tx);
        let hwnd = window.hwnd();
        let priority = extract_string_list(&config, "media.priority");
        let tx = tx.clone();
        std::thread::spawn(move || run_media_worker(priority, media_rx, &tx, wake, hwnd))
    };
    let activations = notifications::Activations::default();
    let desktop_popups = notifications::DesktopPopups::configured(&config, work, target_dpi);
    let notify_worker = spawn_notifications(&rt, &config, &tx);
    let controls_visible = false;
    let controls_since: Option<Instant> = None;

    let clip_path = PathBuf::from("data/clipboard.json");
    let clip_max = config.get_u64("clipboard.max").unwrap_or(10) as usize;
    let clip_store = ClipboardStore::load(&clip_path)
        .inspect_err(|error| {
            warn!(%error, "could not read clipboard history");
        })
        .ok();
    if let Some(store) = &clip_store {
        sync_clipboard_views(store, &clip_path, &mut expanded);
    }

    let knowledge_dir = PathBuf::from(resources::KNOWLEDGE_DIR);
    let knowledge_sync = {
        let tx = tx.clone();
        rt.spawn(sync_queue(
            knowledge_dir,
            config.clone(),
            move || {
                let _ = tx.send(AsyncMsg::KnowledgeChanged);
            },
        ))
    };

    let minimized_for_maximize = false;
    let compact_on_maximize = config
        .get_bool("island.compact_on_maximize")
        .unwrap_or(true);
    let auto_cycle_s = config.get_u64("island.auto_cycle_s").unwrap_or(30);
    let media_auto_show = config.get_bool("media.auto_show").unwrap_or(true);
    let hover_expand = config.get_bool("island.hover_expand").unwrap_or(true);
    let hide_fullscreen = config.get_bool("island.hide_fullscreen").unwrap_or(true);
    let hover_expand_ms = config.get_u64("island.hover_expand_ms").unwrap_or(120);
    let collapse_delay_ms = config.get_u64("island.collapse_delay_ms").unwrap_or(320);
    let blur_interval = Duration::from_secs_f64(1.0 / isl_cfg.blur_fps.max(1) as f64);

    let running = true;
    let passthrough = isl_cfg.passthrough;
    let base_view = compact.mode;
    let display_hz = window.refresh_hz().clamp(24, 1000);
    let interaction_period = animation_period(display_hz);
    let last_tick = Instant::now();
    let previous_animation = false;
    let geometry_in_motion = false;
    let last_motion_frame = false;
    let last_capture = Instant::now() - Duration::from_secs(10);
    let last_background_change = Instant::now();
    let last_gpu_trim = Instant::now();
    // Also retire startup allocations when the island stays completely still.
    let needs_gpu_trim = true;
    let frames_since_trim: u64 = 0;
    let last_service_poll = Instant::now();
    let last_blocker_scan = None;
    let last_cycle = Instant::now();
    let last_sig: u64 = 0;
    let last_clip_sequence = clipboard_sequence();
    let mut last_vol_key: Option<(u32, bool)> = None;
    let last_power = wisland_win32::query_power_status();
    let low_battery_notified =
        last_power.is_some_and(|p| !p.ac_online && p.percent.is_some_and(|v| v <= 20));
    let last_caps_lock = wisland_win32::caps_lock_on();
    let last_device_event: Option<Instant> = None;
    let activity_until: Option<Instant> = None;
    let volume_until: Option<Instant> = None;
    let clipboard_copied_until: Option<Instant> = None;
    let hover_enter_at: Option<Instant> = None;
    let hover_leave_at: Option<Instant> = None;
    let breath_color = kind_light_color("feishu");
    let breath_started: Option<Instant> = None;
    let breath_until: Option<Instant> = None;
    let dirty = true;

    let last_compact_size = (init_w, init_h);
    let pointer_press: Option<PointerPress> = None;
    let tab_drag: Option<TabDragState> = None;
    let active_slider = None;
    let last_brightness_edit = None;
    let show_normal_compact = false;
    let fs_hidden = false;
    let backdrop_needs_refresh = false;
    let last_foreground_hwnd = IslandWindow::foreground_window();
    let capturing = false;
    let media_app_id = String::new();
    let settings_panel: Option<SettingsPanel> = None;
    let settings_request: Option<&'static str> = None;
    let last_settings_category = 0;
    let settings_dark = theme.palette().dark;
    wisland_win32::set_popup_theme_dark(settings_dark);
    let health_generation = 0;
    let apply_previous = None;
    let weather_refresh = false;
    let weather_reset_cache = false;
    let weather_add_busy = false;
    let weather_status_until = None;
    let previous_tab = expanded.active_tab;
    let nav_spring = wisland_core::spring::Spring::new(1.0, 340.0, 0.64, 0.003);
    let prev_stock_subtab = expanded.m4.stock_subtab;
    let stock_subtab_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let stock_subtab_slide_spring = wisland_core::spring::Spring::new(0.0, 380.0, 0.78, 0.004);
    let prev_knowledge_filter = 0usize;
    let knowledge_filter_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let knowledge_filter_slide_spring = wisland_core::spring::Spring::new(0.0, 380.0, 0.78, 0.004);
    let prev_stock_market = expanded.m4.stock_market;
    let stock_market_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let prev_research_sec = expanded.m4.research_active_section;
    let research_sec_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let prev_clash_mode_idx = 0usize;
    let clash_mode_spring = wisland_core::spring::Spring::new(0.0, 420.0, 0.74, 0.004);
    let wheel_remainder = 0.0_f32;
    let stock_wheel_remainder = 0.0_f32;
    let market_wheel_remainder = 0.0_f32;
    let compact_switch_at = None;
    let suppress_media_auto_show = false;
    let resume_until: Option<Instant> = None;
    let flash_processes = extract_flash_processes(&config);
    let last_flash_by_kind: BTreeMap<String, Instant> = BTreeMap::new();
    let pet = home_state::PetController::new(Instant::now());
    let pomodoro = home_state::PomodoroTimer::default();
    let monitor_sampler = wisland_win32::SystemMonitorSampler::new();
    let monitor_active = false;
    let last_monitor_sample = Instant::now() - Duration::from_secs(2);
    let download_watcher = if benchmark_mode {
        None
    } else {
        wisland_win32::DownloadWatcher::start()
    };
    let activity_open_path: Option<PathBuf> = None;
    let cover_hover = wisland_core::spring::Spring::new(0.0, 260.0, 0.6, 0.004);
    let media_timeline = home_state::MediaTimeline::new(Instant::now());
    if let Some(vol) = audio.volume_status() {
        expanded.volume_pct = (vol.volume * 100.0).round() as u32;
        expanded.m4.volume_muted = vol.muted;
        expanded.home.muted = vol.muted;
        compact.volume = vol.volume;
        compact.muted = vol.muted;
        last_vol_key = Some((expanded.volume_pct, vol.muted));
    }

    let sample_at = Instant::now();
    let sample_cpu = profile_time.and_then(|_| wisland_win32::window::process_usage());
    let (loops, frames, captures) = (0_u64, 0_u64, 0_u64);

    let app = AppState {
        t_start,
        profile_time,
        config_path,
        config,
        isl_cfg,
        scale,
        win_w,
        win_h,
        placement,
        window: &window,
        composition,
        renderer,
        excluded,
        has_initial_backdrop,
        theme,
        compact,
        expanded,
        message_kinds,
        body_preview,
        launcher_icons_pending,
        geom,
        hit_geom,
        hotkeys,
        last_input_rgn,
        rt,
        tx,
        rx,
        ctrl_tx: None,
        resources: resources::IdleResources::default(),
        clash_snapshot,
        bilibili_bridge,
        bilibili_cache,
        stocks_wake,
        stocks_worker,
        weather_cities,
        weather_data,
        weather_selected,
        weather_pending_selection,
        weather_generation,
        weather_worker,
        weather_wake,
        ledger_path,
        fund_code,
        fund_request_id,
        minute_request_id,
        fund_quote,
        simulation_request_id,
        research_report,
        audio,
        meter: None,
        lyrics_service: None,
        lyrics_job,
        lyrics_track,
        track_details: Default::default(),
        details_job: None,
        lyric_key,
        lyric_generation,
        retry_lyrics,
        line_index,
        media_tx,
        playback_request: None,
        timeline_visible,
        media_worker,
        activations,
        desktop_popups,
        notify_worker,
        controls_visible,
        controls_since,
        clip_path,
        clip_max,
        clip_store,
        knowledge_store: None,
        knowledge_sync,
        capture_worker: None,
        minimized_for_maximize,
        compact_on_maximize,
        auto_cycle_s,
        media_auto_show,
        hover_expand,
        hide_fullscreen,
        hover_expand_ms,
        collapse_delay_ms,
        blur_interval,
        running,
        passthrough,
        base_view,
        display_hz,
        interaction_period,
        last_tick,
        previous_animation,
        geometry_in_motion,
        last_motion_frame,
        last_capture,
        last_background_change,
        last_gpu_trim,
        needs_gpu_trim,
        frames_since_trim,
        last_service_poll,
        last_blocker_scan,
        last_cycle,
        last_sig,
        last_clip_sequence,
        last_vol_key,
        last_power,
        low_battery_notified,
        last_caps_lock,
        last_device_event,
        activity_until,
        volume_until,
        clipboard_copied_until,
        hover_enter_at,
        hover_leave_at,
        breath_color,
        breath_started,
        breath_until,
        dirty,
        last_compact_size,
        pointer_press,
        tab_drag,
        active_slider,
        last_brightness_edit,
        show_normal_compact,
        fs_hidden,
        backdrop_needs_refresh,
        last_foreground_hwnd,
        capturing,
        media_app_id,
        settings_panel,
        settings_request,
        last_settings_category,
        settings_dark,
        health_generation,
        apply_previous,
        weather_refresh,
        weather_reset_cache,
        weather_add_busy,
        weather_status_until,
        previous_tab,
        nav_spring,
        prev_stock_subtab,
        stock_subtab_spring,
        stock_subtab_slide_spring,
        prev_knowledge_filter,
        knowledge_filter_spring,
        knowledge_filter_slide_spring,
        prev_stock_market,
        stock_market_spring,
        prev_research_sec,
        research_sec_spring,
        prev_clash_mode_idx,
        clash_mode_spring,
        wheel_remainder,
        stock_wheel_remainder,
        market_wheel_remainder,
        compact_switch_at,
        suppress_media_auto_show,
        resume_until,
        flash_processes,
        last_flash_by_kind,
        pet,
        pomodoro,
        monitor_sampler,
        monitor_active,
        last_monitor_sample,
        download_watcher,
        activity_open_path,
        pending_update: None,
        update_installing: false,
        cover_hover,
        media_timeline,
        sample_at,
        sample_cpu,
        loops,
        frames,
        captures,
        plugins,
    };
    let mut app = app;
    if !init_plugin_effects.is_empty() {
        app.apply_plugin_effects(init_plugin_effects, Instant::now());
    }
    app.run();
}
