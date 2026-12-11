#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod funds;
mod knowledge_capture;
mod notifications;
mod research;
mod settings_input;
mod stock_alerts;
mod translation;

use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use knowledge_capture::{CaptureRequest, Material, run_capture_worker, sync_queue};
use tokio::sync::mpsc;
use tracing::{info, warn};
use wisland_core::config::Config;
use wisland_core::shape::{Edge, PointF, RectF};
use wisland_core::state::{
    BREATH_BAND, EXP_W, IslandGeometry, IslandMode, NAV_H, PAD, WIN_H, WIN_W,
};
use wisland_core::theme::{
    Glyphs, MotionMode, ThemeMode, ThemeState, kind_color, kind_light_color,
};
use wisland_knowledge::{KnowledgeStore, TaskState};
use wisland_render::{
    ActivityBanner, CardTone, ClipboardCardView, CompactRenderState, CompactViewMode,
    ExpandedRenderState, GlassFrame, GpuPreference, KnowledgeCardView, LauncherTileView,
    LiquidGlassRenderer, MessageHistoryRow, PageKey, SettingRowView, StockRowView, WeatherHourView,
    WeatherPageView, layout_expanded_hit_zones, layout_settings_hit_zones,
};
use wisland_services::fund_workflows::{PublishedNav, published_nav, simulate, valid_code};
use wisland_services::translate::TranslateService;
use wisland_services::weather::{FORECAST_FIELDS, WeatherForecast};
use wisland_services::{
    lyrics::{LyricsService, LyricsTrack},
    stocks::StockService,
};
use wisland_win32::tray::{
    CMD_EXIT, CMD_SETTINGS, CMD_THEME_AUTO, CMD_THEME_DARK, CMD_THEME_LIGHT, CMD_THEME_ROUGE,
    CMD_THEME_SKY, CMD_TOGGLE_EXPAND, CMD_TOGGLE_PASSTHROUGH,
};
use wisland_win32::{
    AudioEndpoint, ClashEndpoint, ClipboardStore, DirectCompositionHost, HotkeyManager,
    IslandInstance, IslandWindow, MediaController, MouseButton, ToastApp, TrayIcon, TrayMenuItem,
    WinEvent, WpnDbPoller, attach_parent_console, capture_screen_region, clipboard_sequence,
    discover_clash_endpoint, enable_per_monitor_dpi,
    expand_env_vars, launch_app, parse_clash_mode_json, process_working_set_mb, prompt_text,
    query_foreground_state, query_radios, read_clipboard_files, read_clipboard_image,
    read_clipboard_text, send_ctrl_v, view_text, write_clipboard_text,
};

const HOTKEY_TOGGLE_ID: i32 = 1;
const HOTKEY_CLIPBOARD_ID: i32 = 2;
const HOTKEY_TRANSLATE_ID: i32 = 3;
const HOTKEY_KNOWLEDGE_ID: i32 = 4;
fn page_content_height(expanded: &ExpandedRenderState) -> f32 {
    if expanded.settings.open {
        380.0
    } else {
        expanded.active_tab.preferred_height()
    }
}
const DRAG_SLOP: f32 = 8.0;

enum AsyncMsg {
    Stocks(Vec<StockRowView>, Vec<wisland_services::stocks::StockAlert>),
    Weather(WeatherPageView),
    Translated(Result<String, String>),
    ClashMode(Result<String, String>),
    Captured(String, bool),
    KnowledgeChanged,
    Media(wisland_win32::MediaState),
    Lyrics(String, String, Option<Arc<LyricsTrack>>),
    Notifications(Vec<wisland_win32::NotificationItem>),
    FundQuote(String, Result<PublishedNav, String>),
    FundSimulation(u64, String, Vec<String>),
    ResearchDone(Vec<String>),
}

fn main() {
    let t_start = Instant::now();
    enable_per_monitor_dpi();
    let benchmark_mode = std::env::args().any(|a| a == "--benchmark");
    if benchmark_mode {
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
    let win_w = WIN_W * scale;
    let win_h = WIN_H * scale;
    let edge = isl_cfg.edge;
    let pos_frac = (isl_cfg.pos as f32).clamp(0.0, 1.0);

    let window =
        IslandWindow::new(win_w, win_h, &window_title).expect("failed to create Win32 window");
    window.set_keep_on_top(isl_cfg.keep_on_top);
    window.set_passthrough(isl_cfg.passthrough);
    let _ = window.set_exclude_from_capture(isl_cfg.exclude_from_capture);

    let (work, target_dpi) = IslandWindow::monitor_work_rect(
        isl_cfg.screen as usize,
        config.get_str("island.screen_name").unwrap_or_default(),
    );
    let (win_x, win_y) = compute_window_origin(work, win_w, win_h, edge, pos_frac);
    window.set_position(
        (win_x * target_dpi).round() as i32,
        (win_y * target_dpi).round() as i32,
    );
    let dpi = window.dpi_scale();

    let dcomp = DirectCompositionHost::new(window.hwnd()).expect("DirectComposition init failed");
    let (phys_w, phys_h) = window.physical_size();

    let gpu_pref = if isl_cfg
        .gpu_preference
        .eq_ignore_ascii_case("high_performance")
    {
        GpuPreference::HighPerformance
    } else {
        GpuPreference::LowPower
    };
    let mut renderer = unsafe {
        LiquidGlassRenderer::new_for_composition_visual(
            dcomp.visual_ptr(),
            phys_w,
            phys_h,
            gpu_pref,
            &isl_cfg.font_family,
        )
    }
    .expect("Direct2D/DirectComposition renderer init failed");
    dcomp.commit().expect("DirectComposition commit failed");

    // Capture initial screen backdrop BEFORE showing the window so frosted glass works out-of-the-box
    // even when exclude_from_capture == false (zero flicker).
    let mut has_initial_backdrop = false;
    let mut theme = ThemeState::new(isl_cfg.theme);
    if !benchmark_mode {
        let (px, py) = window.screen_origin();
        if let Some(bd) = capture_screen_region(px, py, phys_w as i32, phys_h as i32, 8) {
            renderer.upload_backdrop(bd.width, bd.height, &bd.rgba);
            if isl_cfg.theme == ThemeMode::Auto && bd.luminance > 0.56 {
                theme = ThemeState::new(ThemeMode::Light);
                theme.set_mode(ThemeMode::Auto);
            }
            theme.feed_luminance(bd.luminance, 0.0);
            has_initial_backdrop = true;
        }
    }

    let mut compact = CompactRenderState {
        mode: match isl_cfg.compact_view.as_str() {
            "pet" => CompactViewMode::Pet,
            "media" => CompactViewMode::Media,
            _ => CompactViewMode::Clock,
        },
        time_text: Local::now().format("%H:%M").to_string(),
        ..Default::default()
    };
    let mut expanded = ExpandedRenderState::default();
    let mut message_kinds = extract_string_list(&config, "notify.modules");
    let body_preview = extract_string_list(&config, "notify.body_preview");
    message_kinds.extend(body_preview.iter().cloned());
    if config.get_bool("dsh.enabled").unwrap_or(true) {
        message_kinds.push("dsh".into());
    }
    expanded.m4.msg_counts = [
        ("qq", "QQ"),
        ("wechat", "微信"),
        ("mail", "邮件"),
        ("feishu", "飞书"),
        ("dingtalk", "钉钉"),
        ("dsh", "DeepSeek"),
    ]
    .into_iter()
    .filter(|(key, _)| message_kinds.iter().any(|item| item == key))
    .map(|(key, label)| (key.into(), label.into(), 0))
    .collect();

    let hidden = extract_string_list(&config, "island.hidden_tabs");
    expanded.visible_tabs.retain(|page| {
        matches!(page, PageKey::Home | PageKey::Messages)
            || !hidden.iter().any(|key| key == page.as_str())
    });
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
    if let Some(city) = config.get_str("weather.city") {
        expanded.m4.weather.city = city.to_owned();
    }
    expanded.m4.launcher = extract_launcher_tiles(&config);
    expanded.settings.gpu_label = renderer.adapter_name().to_owned();
    expanded.settings.custom_build = PathBuf::from("CUSTOM_BUILD").exists();
    sync_settings_rows(&config, &mut expanded.settings);

    let clash_endpoint: Option<ClashEndpoint> = config
        .get_str("clash.config_dir")
        .map(|d| PathBuf::from(expand_env_vars(d)))
        .and_then(|dir| {
            let ep = discover_clash_endpoint(&dir);
            if ep.is_some() {
                info!(?dir, "discovered Clash controller endpoint");
            }
            ep
        });

    let (init_w, init_h) = compact.size_hint_for_edge(edge);
    let bounds = RectF {
        x: 0.0,
        y: 0.0,
        w: win_w,
        h: win_h,
    };
    let mut geom = IslandGeometry::new(bounds, edge, 0.5, init_w * scale, init_h * scale);
    geom.motion_mode = isl_cfg.motion;
    geom.set_layout_scale(scale);
    if isl_cfg.expand_mode == "always" {
        geom.set_expanded(true, page_content_height(&expanded) * scale);
    }

    let hit_geom = Arc::new(Mutex::new(geom.clone()));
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

    window.set_input_region(body_bounds(&geom));
    window.show();
    let mut last_input_rgn = body_bounds(&geom);

    let paths = geom.build_paths();
    let first_frame = GlassFrame {
        viewport_logical: (win_w, win_h),
        dpi_scale: dpi,
        body_rect: body_bounds(&geom),
        paths: &paths,
        palette: *theme.palette(),
        edge: geom.edge,
        breath_color: kind_light_color("feishu"),
        breath_alpha: geom.breath_alpha.x,
        breath_band_px: breath_band_px(&geom),
        use_backdrop: isl_cfg.exclude_from_capture || has_initial_backdrop,
        compact: Some(&compact),
        compact_alpha: 1.0,
        expanded: None,
        expanded_alpha: 0.0,
    };
    renderer
        .render_frame(&first_frame)
        .expect("first frame render failed");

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
        .enable_all()
        .build()
        .expect("tokio runtime");
    let (tx, mut rx) = mpsc::unbounded_channel::<AsyncMsg>();

    let mut clash_busy = false;
    if let Some(endpoint) = &clash_endpoint {
        request_clash(&rt, endpoint.clone(), None, &tx);
        clash_busy = true;
    }

    // Spawn periodic Stocks poller
    {
        let watchlist = extract_string_list(&config, "stocks.watchlist");
        let interval_s = config.get_u64("stocks.interval").unwrap_or(5).max(3);
        let settings = config.clone();
        let enabled = expanded.visible_tabs.contains(&PageKey::Stocks);
        let tx = tx.clone();
        rt.spawn(async move {
            let Ok(svc) = StockService::new() else { return };
            if !enabled || watchlist.is_empty() {
                return;
            }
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
                            name: q.name,
                            price: format!("{:.2}", q.price),
                            pct_text: format!("{:+.2}%", q.pct),
                            is_up: q.pct >= 0.0,
                        })
                        .collect();
                    let _ = tx.send(AsyncMsg::Stocks(rows, alerts));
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
        });
    }

    let weather_worker = rt.spawn(run_weather_worker(config.clone(), tx.clone()));
    let ledger_path = PathBuf::from("data/fund_contributions.json");
    let mut fund_code = config
        .get_str("stocks.fund_code")
        .unwrap_or_default()
        .to_owned();
    let mut fund_pending = fund_code.clone();
    let mut fund_quote: Option<PublishedNav> = None;
    let mut simulation_request_id = 0;
    let mut research_running = false;
    let mut research_report: Option<String> = None;
    expanded.m4.stock_details = [
        vec!["输入六位基金代码，查询已公布净值".into()],
        funds::ledger_lines(funds::read_ledger(&ledger_path), &fund_code, None),
        vec!["用同一笔预算对比每周和每月定投".into()],
        vec!["通过已配置的 TradingAgents 分析指定股票".into()],
    ];
    if valid_code(&fund_code) {
        query_fund(&rt, fund_code.clone(), &tx);
    }

    // Lazily initialize OS services, ClipboardStore, and KnowledgeStore after first frame.
    let audio = AudioEndpoint::default();
    let lyrics_service = config.get_bool("media.lyrics").unwrap_or(true).then(|| {
        Arc::new(LyricsService::new(
            config
                .get_str("media.lyrics_sources")
                .unwrap_or("kugou,netease,lrclib")
                .split(','),
        ))
    });
    let mut lyrics_job: Option<tokio::task::JoinHandle<()>> = None;
    let mut lyrics_track: Option<Arc<LyricsTrack>> = None;
    let mut media_position = 0.0;
    let (media_tx, media_rx) = std::sync::mpsc::channel();
    let media_worker = {
        let priority = extract_string_list(&config, "media.priority");
        let tx = tx.clone();
        std::thread::spawn(move || run_media_worker(&priority, media_rx, &tx))
    };
    let notify_apps = extract_toast_apps(&config);
    let mut desktop_popups = notifications::DesktopPopups::configured(&config, work, target_dpi);
    let dsh = config
        .get_bool("dsh.enabled")
        .unwrap_or(true)
        .then(|| {
            let path = notifications::dsh_sessions_dir(&config)?;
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
    let notify_worker = {
        let tx = tx.clone();
        rt.spawn(async move {
            let mut poller = WpnDbPoller::new(notify_apps);
            let mut dsh = dsh;
            let mut first_scan = true;
            loop {
                let Ok((returned, watcher, notes)) = tokio::task::spawn_blocking(move || {
                    let mut notes = poller.poll();
                    if let Some(watcher) = &mut dsh {
                        if let Ok(replies) = watcher.scan()
                            && !first_scan
                        {
                            notes.extend(replies.into_iter().map(|reply| {
                                wisland_win32::NotificationItem {
                                    id: 0,
                                    kind: "dsh".into(),
                                    name: "DeepSeek".into(),
                                    sender: reply.title,
                                    body: reply.body,
                                    app_id: reply.session_id,
                                    timestamp: reply.timestamp,
                                }
                            }));
                        }
                    }
                    (poller, dsh, notes)
                })
                .await
                else {
                    break;
                };
                poller = returned;
                dsh = watcher;
                first_scan = false;
                if !notes.is_empty() && tx.send(AsyncMsg::Notifications(notes)).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        })
    };
    let radios = query_radios();
    expanded.m4.wifi_on = radios.wifi.unwrap_or(false);
    expanded.m4.bt_on = radios.bluetooth.unwrap_or(false);

    let clip_path = PathBuf::from("data/clipboard.json");
    let clip_max = config.get_u64("clipboard.max").unwrap_or(10) as usize;
    let mut clip_store = ClipboardStore::load(&clip_path)
        .inspect_err(|error| {
            warn!(%error, "could not read clipboard history");
        })
        .ok();
    if let Some(store) = &clip_store {
        sync_clipboard_views(store, &mut expanded);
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
    let knowledge_sync = {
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
    let compact_on_maximize = config
        .get_bool("island.compact_on_maximize")
        .unwrap_or(true);
    let auto_cycle_s = config.get_u64("island.auto_cycle_s").unwrap_or(30);
    let media_auto_show = config.get_bool("media.auto_show").unwrap_or(true);
    let hover_expand = config.get_bool("island.hover_expand").unwrap_or(true);
    let hide_fullscreen = config.get_bool("island.hide_fullscreen").unwrap_or(false);
    let hover_expand_ms = config.get_u64("island.hover_expand_ms").unwrap_or(120);
    let collapse_delay_ms = config.get_u64("island.collapse_delay_ms").unwrap_or(320);
    let blur_interval = Duration::from_secs_f64(1.0 / isl_cfg.blur_fps.max(1) as f64);

    let mut running = true;
    let mut passthrough = isl_cfg.passthrough;
    let mut base_view = compact.mode;
    let mut last_tick = Instant::now();
    let mut last_capture = Instant::now() - Duration::from_secs(10);
    let mut last_service_poll = Instant::now();
    let mut last_cycle = Instant::now();
    let mut last_sig: u64 = 0;
    let mut last_clip_sequence = clipboard_sequence();
    let mut last_vol_key: Option<(u32, bool)> = None;
    let mut activity_until: Option<Instant> = None;
    let mut volume_until: Option<Instant> = None;
    let mut hover_enter_at: Option<Instant> = None;
    let mut hover_leave_at: Option<Instant> = None;
    let mut breath_color = kind_light_color("feishu");
    let mut dirty = true;

    let mut last_compact_size = (init_w, init_h);
    let mut press_origin: Option<PointF> = None;
    let mut drag_offset: PointF = PointF::new(0.0, 0.0);
    let mut dragging = false;

    while running {
        let now = Instant::now();
        let dt = (now - last_tick).as_secs_f32().clamp(0.001, 0.05);
        last_tick = now;
        compact.anim_time_s = t_start.elapsed().as_secs_f32();

        // Drain async background messages (Stocks / Weather / Translate / Clash)
        while let Ok(msg) = rx.try_recv() {
            match msg {
                AsyncMsg::Stocks(rows, alerts) => {
                    expanded.m4.stocks = rows;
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
                AsyncMsg::FundQuote(code, result) if code == fund_pending => {
                    match result {
                        Ok(quote) => {
                            let changed = quote.code != fund_code;
                            fund_code.clone_from(&quote.code);
                            expanded.m4.stock_details[0] = funds::quote_lines(&quote);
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
                AsyncMsg::ResearchDone(lines) => {
                    research_running = false;
                    if lines.len() > 1 {
                        research_report = Some(lines.join("\n\n"));
                        expanded.m4.stock_details[3] =
                            vec![lines[0].clone(), "点击报告区域查看全文".into()];
                    } else {
                        expanded.m4.stock_details[3] = lines;
                    }
                    dirty = true;
                }
                AsyncMsg::Weather(weather) => {
                    compact.weather_glyph = (weather.glyph != '\0').then_some(weather.glyph);
                    compact.weather_temp =
                        (!weather.temp_text.is_empty()).then(|| weather.temp_text.clone());
                    expanded.m4.weather = weather;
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
                AsyncMsg::KnowledgeChanged => {
                    if let Some(store) = &knowledge_store {
                        sync_knowledge_views(store, &mut expanded);
                        dirty |= geom.expanded && expanded.active_tab == PageKey::Knowledge;
                    }
                }
                AsyncMsg::Lyrics(title, artist, track) => {
                    if title == compact.media_title && artist == compact.media_artist {
                        lyrics_track = track;
                        dirty = true;
                    }
                }
                AsyncMsg::Media(m) => {
                    media_position = m.position_s;
                    if m.title != compact.media_title || m.artist != compact.media_artist {
                        if let Some(job) = lyrics_job.take() {
                            job.abort();
                        }
                        lyrics_track = None;
                        compact.lyric_line = None;
                        if !m.title.is_empty()
                            && let Some(service) = &lyrics_service
                        {
                            let service = Arc::clone(service);
                            let (title, artist) = (m.title.clone(), m.artist.clone());
                            let tx = tx.clone();
                            lyrics_job = Some(rt.spawn(async move {
                                let track = service.fetch(&title, &artist).await;
                                let _ = tx.send(AsyncMsg::Lyrics(title, artist, track));
                            }));
                        }
                    }
                    let progress = if m.duration_s > 0.0 {
                        (m.position_s / m.duration_s).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                    if progress != expanded.m4.media_progress {
                        expanded.m4.media_progress = progress;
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
                        expanded.m4.media_title.clone_from(&m.title);
                        expanded.m4.media_artist.clone_from(&m.artist);
                        expanded.m4.media_playing = m.playing;
                        compact.media_title = m.title;
                        compact.media_artist = m.artist;
                        compact.media_playing = m.playing;
                        dirty = true;
                    }
                }
                AsyncMsg::Notifications(notes) => {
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
                                wisland_render::PopupItem {
                                    kind: note.kind.clone(),
                                    title: title.clone(),
                                    body: note.body.clone(),
                                    age_s: 0.0,
                                },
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
                        geom.breath_alpha.to(1.0, Some(120.0), Some(0.9));
                        compact.pet_surprise = 1.0;
                        activity_until = Some(now + Duration::from_secs(4));
                        dirty = true;
                    }
                }
                AsyncMsg::ClashMode(result) => {
                    clash_busy = false;
                    match result {
                        Ok(mode) => expanded.m4.clash_mode = mode,
                        Err(message) => {
                            compact.activity = Some(ActivityBanner {
                                glyph: Glyphs::BOLT,
                                title: message,
                                sub: String::new(),
                                accent: Some(theme.palette().on),
                            });
                            activity_until = Some(now + Duration::from_secs(3));
                        }
                    }
                    dirty = true;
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
                        expanded.settings.open = false;
                        geom.set_expanded(true, page_content_height(&expanded) * scale);
                        dirty = true;
                    }
                    HOTKEY_TRANSLATE_ID => {
                        expanded.active_tab = PageKey::Translate;
                        expanded.settings.open = false;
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
                    CMD_SETTINGS => {
                        passthrough = false;
                        window.set_passthrough(false);
                        expanded.settings.open = true;
                        sync_settings_rows(&config, &mut expanded.settings);
                        geom.set_expanded(true, page_content_height(&expanded) * scale);
                        hover_leave_at = None;
                        dirty = true;
                    }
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
                    }
                    _ => {}
                },
                WinEvent::FilesDropped(paths) => {
                    let materials = paths.into_iter().map(Material::File).collect();
                    let _ = capture_tx.send(CaptureRequest::new(materials, &config));
                }
                WinEvent::MouseWheel { delta } if !geom.expanded => {
                    base_view = cycle_compact_view(base_view, delta >= 0.0);
                    last_cycle = now;
                    dirty = true;
                }
                WinEvent::MouseWheel { delta } if geom.expanded && !expanded.settings.open => {
                    let (offset, count) = match expanded.active_tab {
                        PageKey::Clipboard => (
                            &mut expanded.clipboard_offset,
                            expanded.clipboard_cards.len(),
                        ),
                        PageKey::Knowledge => (
                            &mut expanded.knowledge_offset,
                            expanded.knowledge_cards.len(),
                        ),
                        _ => continue,
                    };
                    let old = *offset;
                    *offset = if delta > 0.0 {
                        offset.saturating_sub(2)
                    } else {
                        offset
                            .saturating_add(2)
                            .min(count.saturating_sub(1) / 2 * 2)
                    };
                    dirty |= old != *offset;
                }
                WinEvent::MouseUp {
                    button: MouseButton::Right,
                    logical,
                    ..
                } => {
                    let zones = layout_expanded_hit_zones(body_bounds(&geom), &expanded);
                    if geom.expanded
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
                        sync_clipboard_views(store, &mut expanded);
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
                    logical,
                    ..
                } => {
                    press_origin = Some(logical);
                    drag_offset = PointF::new(geom.cx.x - logical.x, geom.cy.x - logical.y);
                    dragging = false;
                    hover_leave_at = None;
                }
                WinEvent::MouseMove { logical, .. } => {
                    hover_leave_at = None;
                    if let Some(origin) = press_origin {
                        let dist = (logical.x - origin.x).hypot(logical.y - origin.y);
                        if !dragging && dist >= DRAG_SLOP {
                            dragging = true;
                            window.clear_input_region();
                            window.set_mouse_capture();
                            geom.begin_drag();
                        }
                        if dragging {
                            geom.drag_to(PointF::new(
                                logical.x + drag_offset.x,
                                logical.y + drag_offset.y,
                            ));
                            dirty = true;
                        }
                    } else if geom.expanded {
                        let zones = layout_expanded_hit_zones(body_bounds(&geom), &expanded);
                        let hover = zones.hit_tab(logical);
                        if hover != expanded.hover_tab {
                            expanded.hover_tab = hover;
                            dirty = true;
                        }
                    } else if hover_expand
                        && isl_cfg.expand_mode == "hover"
                        && geom.mode == IslandMode::Anchored
                        && geom.hit_test(logical)
                    {
                        if hover_enter_at.is_none() {
                            hover_enter_at = Some(now);
                        }
                    }
                }
                WinEvent::MouseUp {
                    button: MouseButton::Left,
                    logical,
                    ..
                } => {
                    if dragging {
                        window.release_mouse_capture();
                        geom.end_drag();
                        let (work_now, dpi_now) = IslandWindow::monitor_work_rect(
                            isl_cfg.screen as usize,
                            config.get_str("island.screen_name").unwrap_or_default(),
                        );
                        let (ox, oy) = window.screen_origin();
                        let screen_cx = ox as f32 / dpi_now + geom.cx.x;
                        let screen_cy = oy as f32 / dpi_now + geom.cy.x;
                        let new_pos = if geom.edge.is_horizontal() {
                            ((screen_cx - work_now.x - win_w * 0.5)
                                / (work_now.w - win_w).max(1.0))
                            .clamp(0.0, 1.0)
                        } else {
                            ((screen_cy - work_now.y - win_h * 0.5)
                                / (work_now.h - win_h).max(1.0))
                            .clamp(0.0, 1.0)
                        };
                        let (nx, ny) =
                            compute_window_origin(work_now, win_w, win_h, geom.edge, new_pos);
                        window.set_position(
                            (nx * dpi_now).round() as i32,
                            (ny * dpi_now).round() as i32,
                        );
                        // Re-center the island cleanly on its anchored edge inside the moved window.
                        if geom.edge.is_horizontal() {
                            geom.cx.snap(win_w * 0.5);
                        } else {
                            geom.cy.snap(win_h * 0.5);
                        }
                        geom.snap_to(geom.edge);
                        let edge_str = match geom.edge {
                            Edge::Top => "top",
                            Edge::Bottom => "bottom",
                            Edge::Left => "left",
                            Edge::Right => "right",
                        };
                        config.set("island.edge", serde_json::json!(edge_str));
                        config.set("island.pos", serde_json::json!(new_pos));
                        let _ = config.save(&config_path);
                        let (pw, ph) = window.physical_size();
                        let (px, py) = window.screen_origin();
                        if let Some(bd) = capture_screen_region(px, py, pw as i32, ph as i32, 8) {
                            last_sig = bd.signature;
                            renderer.upload_backdrop(bd.width, bd.height, &bd.rgba);
                            has_initial_backdrop = true;
                        }
                        let bb = body_bounds(&geom);
                        window.set_input_region(bb);
                        last_input_rgn = bb;
                        dirty = true;
                    } else if press_origin.is_some() {
                        if geom.expanded {
                            let bb = body_bounds(&geom);
                            let zones = layout_expanded_hit_zones(bb, &expanded);
                            if expanded.settings.open {
                                let content = RectF {
                                    x: bb.x + PAD,
                                    y: bb.y + PAD - 2.0 + NAV_H + 8.0,
                                    w: (bb.w - PAD * 2.0).max(40.0),
                                    h: (bb.h - (PAD - 2.0) - NAV_H - 8.0 - PAD).max(40.0),
                                };
                                let sz = layout_settings_hit_zones(content, &expanded.settings);
                                if sz.hit_close(logical) || zones.hit_settings(logical) {
                                    expanded.settings.open = false;
                                    dirty = true;
                                } else if let Some(cat) = sz.hit_category(logical) {
                                    expanded.settings.category_idx = cat;
                                    sync_settings_rows(&config, &mut expanded.settings);
                                    dirty = true;
                                } else if let Some(key) = sz.hit_row_action(logical) {
                                    let key = key.to_owned();
                                    if key.starts_with("hotkeys.") || key.starts_with("translate.")
                                    {
                                        if let Err(error) = settings_input::edit(
                                            &key,
                                            &mut config,
                                            &config_path,
                                            &window,
                                            &mut hotkeys,
                                        ) {
                                            let _ = tx.send(AsyncMsg::Captured(error, false));
                                        }
                                        if key.starts_with("translate.")
                                            && let Ok((settings, label)) =
                                                translation::resolve(&config)
                                        {
                                            expanded.translate.platform_label = label;
                                            expanded.translate.target_lang = settings.target_lang;
                                        }
                                    } else {
                                        apply_setting_toggle(
                                            &key,
                                            &mut config,
                                            &config_path,
                                            &mut theme,
                                            &mut geom,
                                            &window,
                                            &mut passthrough,
                                        );
                                    }
                                    let next = config.island();
                                    if next.expand_mode != isl_cfg.expand_mode {
                                        hover_enter_at = None;
                                        hover_leave_at = None;
                                        if next.expand_mode == "always"
                                            || next.expand_mode == "never"
                                        {
                                            geom.set_expanded(
                                                next.expand_mode == "always",
                                                page_content_height(&expanded) * scale,
                                            );
                                        }
                                    }
                                    isl_cfg = next;
                                    sync_settings_rows(&config, &mut expanded.settings);
                                    dirty = true;
                                }
                            } else if zones.hit_settings(logical) {
                                expanded.settings.open = true;
                                sync_settings_rows(&config, &mut expanded.settings);
                                dirty = true;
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
                            } else if let Some(tab) = zones.hit_tab(logical) {
                                expanded.active_tab = tab;
                                if tab == PageKey::Knowledge {
                                    if let Some(store) = &knowledge_store {
                                        sync_knowledge_views(store, &mut expanded);
                                    }
                                }
                                dirty = true;
                            } else if let Some(kind) = zones.hit_message(logical) {
                                if let Some(path) = notification_target(&config, kind)
                                    && launch_app(path)
                                {
                                    if let Some((_, _, count)) = expanded
                                        .m4
                                        .msg_counts
                                        .iter_mut()
                                        .find(|(key, _, _)| key == kind)
                                    {
                                        *count = 0;
                                    }
                                    compact.badges.retain(|key| key != kind);
                                    expanded.msg_badge_count = expanded
                                        .m4
                                        .msg_counts
                                        .iter()
                                        .map(|(_, _, count)| count)
                                        .sum();
                                    dirty = true;
                                }
                            } else if let Some(ratio) = zones.hit_media_timeline(logical) {
                                let _ = media_tx.send(MediaCommand::Seek(ratio));
                            } else if zones.hit_media_prev(logical) {
                                let _ = media_tx.send(MediaCommand::Previous);
                            } else if zones.hit_media_play(logical) {
                                let _ = media_tx.send(MediaCommand::PlayPause);
                            } else if zones.hit_media_next(logical) {
                                let _ = media_tx.send(MediaCommand::Next);
                            } else if let Some(path) = zones.hit_launcher(logical) {
                                let _ = launch_app(path);
                            } else if let Some(sub) = zones.hit_stock_subtab(logical) {
                                expanded.m4.stock_subtab = sub;
                                dirty = true;
                            } else if zones.hit_stock_action(logical) {
                                match expanded.m4.stock_subtab {
                                    1 => {
                                        if let Some(code) = prompt_text(
                                            window.hwnd(),
                                            "查询六位基金代码",
                                            &fund_code,
                                            false,
                                        ) {
                                            let code = code.trim().to_owned();
                                            if valid_code(&code) {
                                                fund_pending.clone_from(&code);
                                                expanded.m4.stock_details[0] =
                                                    vec![format!("正在查询 {code}…")];
                                                query_fund(&rt, code, &tx);
                                            } else {
                                                expanded.m4.stock_details[0] =
                                                    vec!["请输入六位基金代码".into()];
                                            }
                                        }
                                    }
                                    2 if valid_code(&fund_code) => {
                                        let result = funds::read_ledger(&ledger_path).and_then(|ledger| {
                                            let entries = ledger.get(&fund_code).map_or(&[][..], Vec::as_slice);
                                            let caption = format!("{fund_code} 定投记录，每行填写 YYYY-MM-DD 金额 份额");
                                            let Some(text) = prompt_text(window.hwnd(), &caption, &funds::edit_text(entries), true) else {
                                                return Ok(ledger);
                                            };
                                            funds::replace_entries(&ledger_path, &fund_code, entries, &text)
                                        });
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
                                        let caption =
                                            "定投模拟，依次填写起始日期 结束日期 总预算 申购费率%";
                                        if let Some(text) =
                                            prompt_text(window.hwnd(), caption, &initial, false)
                                        {
                                            simulation_request_id += 1;
                                            match funds::simulation_request(&text) {
                                                Ok(request) => {
                                                    expanded.m4.stock_details[2] =
                                                        vec!["正在读取历史净值…".into()];
                                                    let tx = tx.clone();
                                                    let code = fund_code.clone();
                                                    let request_id = simulation_request_id;
                                                    rt.spawn(async move {
                                                        let lines = match simulate(&code, request)
                                                            .await
                                                        {
                                                            Ok(result) => funds::simulation_lines(
                                                                &code, result,
                                                            ),
                                                            Err(error) => vec![error],
                                                        };
                                                        let _ = tx.send(AsyncMsg::FundSimulation(
                                                            request_id, code, lines,
                                                        ));
                                                    });
                                                }
                                                Err(error) => {
                                                    expanded.m4.stock_details[2] = vec![error]
                                                }
                                            }
                                        }
                                    }
                                    2 | 3 => {
                                        expanded.m4.stock_details[expanded.m4.stock_subtab - 1] =
                                            vec!["请先查询基金".into()];
                                    }
                                    4 if !research_running => {
                                        let default = expanded
                                            .m4
                                            .stocks
                                            .first()
                                            .map_or("", |stock| stock.code.as_str());
                                        if let Some(code) = prompt_text(
                                            window.hwnd(),
                                            "输入要研究的股票代码",
                                            default,
                                            false,
                                        ) {
                                            research_running = true;
                                            research_report = None;
                                            expanded.m4.stock_details[3] =
                                                vec!["正在生成研究…".into()];
                                            let tx = tx.clone();
                                            let settings = config.clone();
                                            let date = (chrono::Utc::now()
                                                + chrono::TimeDelta::hours(
                                                    if code
                                                        .trim()
                                                        .to_ascii_lowercase()
                                                        .starts_with("us")
                                                    {
                                                        0
                                                    } else {
                                                        8
                                                    },
                                                ))
                                            .date_naive();
                                            rt.spawn(async move {
                                                let report = research::run(settings, &code, date)
                                                    .await
                                                    .unwrap_or_else(|error| vec![error]);
                                                let _ = tx.send(AsyncMsg::ResearchDone(report));
                                            });
                                        }
                                    }
                                    _ => {}
                                }
                                dirty = true;
                            } else if zones.hit_stock_research_report(logical)
                                && let Some(report) = &research_report
                            {
                                view_text(window.hwnd(), "TradingAgents 研究报告", report);
                            } else if let Some(ratio) = zones.hit_volume_ratio(logical) {
                                if audio.set_volume(ratio) {
                                    expanded.volume_pct = (ratio * 100.0).round() as u32;
                                    dirty = true;
                                }
                            } else if let Some(mode) = zones.hit_clash_mode(logical) {
                                if !clash_busy && let Some(endpoint) = &clash_endpoint {
                                    request_clash(&rt, endpoint.clone(), Some(mode), &tx);
                                    clash_busy = true;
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
                            } else if let Some(clip_id) = zones.hit_clipboard_card(logical) {
                                if let Some(item) = clip_store.as_ref().and_then(|store| {
                                    store.items().iter().find(|item| item.id == clip_id)
                                }) && item.copy_to_clipboard(&clip_path)
                                {
                                    last_clip_sequence = clipboard_sequence();
                                    geom.set_expanded(false, page_content_height(&expanded) * scale);
                                    send_ctrl_v();
                                    dirty = true;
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
                        } else if compact.mode == CompactViewMode::Media
                            && !compact.media_title.is_empty()
                        {
                            let _ = media_tx.send(MediaCommand::PlayPause);
                        } else if isl_cfg.expand_mode != "never" {
                            geom.set_expanded(true, page_content_height(&expanded) * scale);
                            dirty = true;
                        }
                    }
                    press_origin = None;
                    dragging = false;
                }
                WinEvent::MouseLeave => {
                    hover_enter_at = None;
                    if geom.expanded && !dragging && isl_cfg.expand_mode == "hover" {
                        hover_leave_at = Some(now);
                    }
                }
                WinEvent::DpiChanged { scale: new_dpi } => {
                    let (pw, ph) = window.physical_size();
                    renderer.resize(pw, ph, new_dpi);
                    dirty = true;
                }
                WinEvent::Wake => {
                    passthrough = false;
                    window.set_passthrough(false);
                    hover_enter_at = None;
                    hover_leave_at = None;
                    geom.set_expanded(true, page_content_height(&expanded) * scale);
                    dirty = true;
                }
                _ => {}
            }
        }

        // Apply debounced hover expand & collapse delays (eliminates border flicker).
        if let Some(t) = hover_enter_at {
            if !geom.expanded && now.duration_since(t) >= Duration::from_millis(hover_expand_ms) {
                hover_enter_at = None;
                geom.set_expanded(true, page_content_height(&expanded) * scale);
                dirty = true;
            }
        }
        if let Some(t) = hover_leave_at {
            if geom.expanded
                && !dragging
                && now.duration_since(t) >= Duration::from_millis(collapse_delay_ms)
            {
                hover_leave_at = None;
                expanded.hover_tab = None;
                geom.set_expanded(false, page_content_height(&expanded) * scale);
                dirty = true;
            }
        }

        // Periodic OS service polling (~4 Hz).
        if now.duration_since(last_service_poll) >= Duration::from_millis(250) {
            last_service_poll = now;

            let new_time = Local::now().format("%H:%M").to_string();
            if new_time != compact.time_text {
                compact.time_text = new_time;
                dirty = true;
            }

            if hide_fullscreen || compact_on_maximize {
                let fg = query_foreground_state(window.hwnd());
                if hide_fullscreen {
                    if fg.is_fullscreen {
                        window.hide();
                    } else {
                        window.show();
                    }
                }
                let maximized = compact_on_maximize && fg.is_maximized;
                if maximized && !minimized_for_maximize && isl_cfg.expand_mode != "always" {
                    geom.set_expanded(false, page_content_height(&expanded) * scale);
                    hover_enter_at = None;
                    dirty = true;
                }
                minimized_for_maximize = maximized;
            }

            if let Some(vol) = audio.volume_status() {
                expanded.volume_pct = (vol.volume * 100.0).round() as u32;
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
                        sync_clipboard_views(store, &mut expanded);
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

        let resolved_mode = if volume_until.is_some_and(|t| now < t) {
            CompactViewMode::Volume
        } else if activity_until.is_some_and(|t| now < t) {
            CompactViewMode::Activity
        } else if media_auto_show && compact.media_playing && !compact.media_title.is_empty() {
            CompactViewMode::Media
        } else {
            if geom.breath_alpha.target > 0.0 {
                geom.breath_alpha.to(0.0, Some(60.0), Some(1.0));
            }
            base_view
        };
        let line = lyrics_track
            .as_ref()
            .and_then(|track| track.line_at(media_position))
            .map(|(_, line)| line);
        let lyric_changed = compact.lyric_line.as_deref() != line;
        if lyric_changed {
            compact.lyric_line = line.map(str::to_owned);
        }
        let mode_changed = resolved_mode != compact.mode;
        compact.mode = resolved_mode;
        let (cw, ch) = compact.size_hint_for_edge(geom.edge);
        if last_compact_size != (cw, ch) {
            last_compact_size = (cw, ch);
            geom.set_compact_size(cw * scale, ch * scale);
        }
        if geom.expanded {
            let want_h = page_content_height(&expanded) * scale;
            let want_total = want_h + (wisland_core::state::NAV_H + wisland_core::state::PAD * 2.0 + 6.0) * scale;
            if (geom.h.target - want_total).abs() > 1.0 {
                geom.set_expanded(true, want_h);
            }
        }
        dirty |= lyric_changed || mode_changed;

        if compact.mode == CompactViewMode::Media && compact.media_playing {
            let p = audio.peak();
            compact.audio_peak = compact.audio_peak * 0.6 + p * 0.4;
            dirty = true;
        }
        if compact.mode == CompactViewMode::Pet && !geom.expanded {
            dirty = true;
        }

        if isl_cfg.exclude_from_capture && now.duration_since(last_capture) >= blur_interval {
            last_capture = now;
            let (pw, ph) = window.physical_size();
            let (px, py) = window.screen_origin();
            if let Some(bd) = capture_screen_region(px, py, pw as i32, ph as i32, 8) {
                if bd.signature != last_sig {
                    last_sig = bd.signature;
                    renderer.upload_backdrop(bd.width, bd.height, &bd.rgba);
                    let elapsed_s = t_start.elapsed().as_secs_f64();
                    if theme.feed_luminance(bd.luminance, elapsed_s) {
                        info!(dark = theme.palette().dark, "auto theme flipped");
                    }
                    dirty = true;
                }
            }
        }

        if let Some(popups) = &mut desktop_popups {
            popups.update(theme.palette(), now, |kind| {
                if let Some(path) = notification_target(&config, kind) {
                    let _ = launch_app(path);
                }
            });
        }
        let animating = geom.step(dt);
        if animating || dirty {
            if let Ok(mut guard) = hit_geom.lock() {
                *guard = geom.clone();
            }
            let paths = geom.build_paths();
            // Smooth crossfade based on current width so expanded UI never squishes inside the pill.
            let (cw, _) = compact.size_hint_for_edge(geom.edge);
            let exp_t =
                ((geom.w.x - cw * scale) / ((EXP_W - cw).max(40.0) * scale)).clamp(0.0, 1.0);
            let compact_alpha = (1.0 - exp_t * 2.5).clamp(0.0, 1.0);
            let expanded_alpha = ((exp_t - 0.55) / 0.45).clamp(0.0, 1.0);

            let bb = body_bounds(&geom);
            if !dragging
                && geom.mode == IslandMode::Anchored
                && ((bb.x - last_input_rgn.x).abs() > 1.0
                    || (bb.y - last_input_rgn.y).abs() > 1.0
                    || (bb.w - last_input_rgn.w).abs() > 1.0
                    || (bb.h - last_input_rgn.h).abs() > 1.0)
            {
                window.set_input_region(bb);
                last_input_rgn = bb;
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
                use_backdrop: isl_cfg.exclude_from_capture || has_initial_backdrop,
                compact: if compact_alpha > 0.01 {
                    Some(&compact)
                } else {
                    None
                },
                compact_alpha,
                expanded: if expanded_alpha > 0.01 {
                    Some(&expanded)
                } else {
                    None
                },
                expanded_alpha,
            };
            if let Err(err) = renderer.render_frame(&frame) {
                warn!(%err, "render_frame error");
            }
            dirty = false;
            std::thread::sleep(Duration::from_millis(8));
        } else {
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    hotkeys.unregister_all(window.hwnd());
    weather_worker.abort();
    knowledge_sync.abort();
    notify_worker.abort();
    drop(media_tx);
    // An OS media session can stop responding while ending. It does not own persistent data.
    drop(media_worker);
    drop(capture_tx);
    let _ = capture_worker.join();
}

fn query_fund(rt: &tokio::runtime::Runtime, code: String, tx: &mpsc::UnboundedSender<AsyncMsg>) {
    let tx = tx.clone();
    rt.spawn(async move {
        let outcome = published_nav(&code).await;
        let _ = tx.send(AsyncMsg::FundQuote(code, outcome));
    });
}

fn request_clash(
    rt: &tokio::runtime::Runtime,
    endpoint: ClashEndpoint,
    requested: Option<&'static str>,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) {
    let tx = tx.clone();
    rt.spawn(async move {
        let result = async {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(4))
                .build()
                .ok()?;
            let url = format!("{}/configs", endpoint.base_url);
            let authorize = |request: reqwest::RequestBuilder| {
                if endpoint.secret.is_empty() {
                    request
                } else {
                    request.bearer_auth(&endpoint.secret)
                }
            };
            if let Some(mode) = requested {
                authorize(client.patch(&url).json(&serde_json::json!({"mode": mode})))
                    .send()
                    .await
                    .ok()?
                    .error_for_status()
                    .ok()?;
            }
            let body = authorize(client.get(&url))
                .send()
                .await
                .ok()?
                .error_for_status()
                .ok()?
                .text()
                .await
                .ok()?;
            parse_clash_mode_json(&body).map(|mode| mode.as_str().to_owned())
        }
        .await;
        if result.is_some() || requested.is_some() {
            let _ = tx.send(AsyncMsg::ClashMode(
                result.ok_or_else(|| "Clash 模式切换失败".into()),
            ));
        } else {
            let _ = tx.send(AsyncMsg::ClashMode(Ok(String::new())));
        }
    });
}

enum MediaCommand {
    Seek(f64),
    Previous,
    PlayPause,
    Next,
}

fn run_media_worker(
    priority: &[String],
    commands: std::sync::mpsc::Receiver<MediaCommand>,
    changes: &mpsc::UnboundedSender<AsyncMsg>,
) {
    use std::sync::mpsc::RecvTimeoutError;
    let media = MediaController::default();
    loop {
        match commands.recv_timeout(Duration::from_millis(250)) {
            Ok(MediaCommand::Seek(ratio)) => {
                let _ = media.seek(priority, ratio);
            }
            Ok(MediaCommand::Previous) => {
                let _ = media.prev(priority);
            }
            Ok(MediaCommand::PlayPause) => {
                let _ = media.play_pause(priority);
            }
            Ok(MediaCommand::Next) => {
                let _ = media.next(priority);
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let state = media.poll_state(priority).unwrap_or_default();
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
    const ORDER: [CompactViewMode; 2] = [CompactViewMode::Clock, CompactViewMode::Pet];
    let idx = ORDER.iter().position(|&m| m == current).unwrap_or(0);
    let next = if forward {
        (idx + 1) % ORDER.len()
    } else {
        (idx + ORDER.len() - 1) % ORDER.len()
    };
    ORDER[next]
}

async fn run_weather_worker(config: Config, tx: mpsc::UnboundedSender<AsyncMsg>) {
    let get_name = |key: &str| {
        config
            .get_str(key)
            .map(str::trim)
            .filter(|name| !name.is_empty())
    };
    let section = ["weather.pinned_city", "weather.ip_city"]
        .into_iter()
        .find(|key| get_name(&format!("{key}.name")).is_some());
    let city = section
        .and_then(|key| get_name(&format!("{key}.name")))
        .or_else(|| get_name("weather.city"))
        .unwrap_or("上海");
    let coordinate_section = section.unwrap_or("weather");
    let mut coordinates = config
        .get_f64(&format!("{coordinate_section}.lat"))
        .zip(config.get_f64(&format!("{coordinate_section}.lon")));
    if coordinates.is_none() && (city == "上海" || city.eq_ignore_ascii_case("shanghai")) {
        coordinates = Some((31.2304, 121.4737));
    }
    let interval = config
        .get_u64("weather.interval_min")
        .unwrap_or(15)
        .clamp(5, 1440);
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    else {
        return;
    };
    let mut weather = WeatherPageView {
        city: city.into(),
        ..Default::default()
    };
    loop {
        if coordinates.is_none() {
            coordinates = geocode_weather(&client, city).await;
        }
        let next = match coordinates {
            Some((lat, lon)) => fetch_weather(&client, city, lat, lon).await,
            None => None,
        };
        let delay = if let Some(next) = next {
            weather = next;
            Duration::from_secs(interval * 60)
        } else {
            if weather.temp_text.is_empty() {
                weather.condition = "暂时无法获取天气".into();
            }
            Duration::from_secs(30)
        };
        if tx.send(AsyncMsg::Weather(weather.clone())).is_err() {
            return;
        }
        tokio::time::sleep(delay).await;
    }
}

async fn geocode_weather(client: &reqwest::Client, city: &str) -> Option<(f64, f64)> {
    let response: serde_json::Value = client
        .get("https://geocoding-api.open-meteo.com/v1/search")
        .query(&[("name", city), ("count", "1"), ("language", "zh")])
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let first = response.pointer("/results/0")?;
    first["latitude"].as_f64().zip(first["longitude"].as_f64())
}

async fn fetch_weather(
    client: &reqwest::Client,
    city: &str,
    lat: f64,
    lon: f64,
) -> Option<WeatherPageView> {
    let forecast: WeatherForecast = client
        .get("https://api.open-meteo.com/v1/forecast")
        .query(&[("latitude", lat), ("longitude", lon)])
        .query(&FORECAST_FIELDS)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let snap = &forecast.current;
    let mut details = Vec::new();
    if let Some(value) = snap.apparent_temperature {
        details.push(format!("体感 {value:.0}°"));
    }
    if let Some(value) = snap.relative_humidity_2m {
        details.push(format!("湿度 {value:.0}%"));
    }
    if let Some(value) = snap.wind_speed_10m {
        details.push(format!("风速 {value:.1} km/h"));
    }
    let hourly = forecast
        .hours()
        .take(6)
        .map(|(timestamp, temp, code)| {
            let local_seconds = timestamp
                .saturating_add(forecast.utc_offset_seconds)
                .rem_euclid(86400);
            WeatherHourView {
                hour: format!(
                    "{:02}:{:02}",
                    local_seconds / 3600,
                    (local_seconds / 60) % 60
                ),
                temp: format!("{temp:.0}°"),
                glyph: weather_glyph(code),
            }
        })
        .collect();
    Some(WeatherPageView {
        city: city.into(),
        temp_text: format!("{:.0}°", snap.temperature),
        condition: weather_code_zh(snap.weather_code).into(),
        glyph: weather_glyph(snap.weather_code),
        details: details.join("  ·  "),
        hourly,
    })
}

fn weather_glyph(code: u8) -> char {
    if code == 0 {
        Glyphs::SUN
    } else {
        Glyphs::CLOUD
    }
}

fn weather_code_zh(code: u8) -> &'static str {
    match code {
        0 => "晴朗",
        1..=3 => "多云",
        45 | 48 => "有雾",
        51..=67 => "降雨",
        71..=77 => "降雪",
        80..=82 => "阵雨",
        95..=99 => "雷暴",
        _ => "阴",
    }
}

fn sync_clipboard_views(store: &ClipboardStore, expanded: &mut ExpandedRenderState) {
    expanded.clipboard_offset = expanded
        .clipboard_offset
        .min(store.items().len().saturating_sub(1) / 2 * 2);
    let mut items: Vec<_> = store.items().iter().collect();
    items.sort_by_key(|item| !item.pinned);
    expanded.clipboard_cards = items
        .into_iter()
        .map(|item| ClipboardCardView {
            id: item.id.clone(),
            preview: if item.kind == "image" {
                "图片".into()
            } else {
                item.text.chars().take(48).collect()
            },
            is_image: item.kind == "image",
            pinned: item.pinned,
            time_label: if item.pinned {
                "已置顶".into()
            } else {
                "点击粘贴".into()
            },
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
    let tasks = match store.list_active(Some(&expanded.knowledge_query), kind_filter) {
        Ok(tasks) => tasks,
        Err(error) => {
            warn!(%error, "could not query knowledge cards");
            return;
        }
    };
    expanded.knowledge_offset = expanded
        .knowledge_offset
        .min(tasks.len().saturating_sub(1) / 2 * 2);
    expanded.knowledge_cards = tasks
        .into_iter()
        .map(|t| {
            let state = t.state;
            let tone = match state {
                TaskState::Done => CardTone::Success,
                TaskState::Remote | TaskState::Received => CardTone::Accent,
                TaskState::Failed | TaskState::Conflict => CardTone::Danger,
                _ => CardTone::Neutral,
            };
            let preview_src = t
                .edited_body
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&t.body);
            KnowledgeCardView {
                id: t.id,
                title: if t.name.is_empty() {
                    "未命名材料".into()
                } else {
                    t.name
                },
                preview: preview_src.chars().take(44).collect(),
                kind_label: t.kind,
                state_label: if t.disposition == "local" {
                    "已保存在本机"
                } else {
                    state.label()
                }
                .into(),
                state_tone: tone,
                tags: t.user_tags,
            }
        })
        .collect();
}

fn sync_settings_rows(config: &Config, settings: &mut wisland_render::SettingsViewState) {
    let gpu_label = settings.gpu_label.clone();
    let isl = config.island();
    settings.rows = match settings.category_idx {
        0 => vec![
            SettingRowView {
                key: "island.theme".into(),
                label: "主题风格".into(),
                value: format!("{:?}", isl.theme),
                toggleable: true,
            },
            SettingRowView {
                key: "island.motion".into(),
                label: "动效风格".into(),
                value: format!("{:?}", isl.motion),
                toggleable: true,
            },
            SettingRowView {
                key: "island.expand_mode".into(),
                label: "展开方式".into(),
                value: isl.expand_mode,
                toggleable: true,
            },
            SettingRowView {
                key: "island.exclude_from_capture".into(),
                label: "防截屏 / 实时毛玻璃".into(),
                value: if isl.exclude_from_capture {
                    "开启"
                } else {
                    "关闭"
                }
                .into(),
                toggleable: true,
            },
            SettingRowView {
                key: "island.passthrough".into(),
                label: "鼠标穿透模式".into(),
                value: if isl.passthrough { "开启" } else { "关闭" }.into(),
                toggleable: true,
            },
        ],
        1 => settings_input::hotkey_rows(config),
        2 => vec![
            SettingRowView {
                key: "media.lyrics".into(),
                label: "显示同步歌词".into(),
                value: if config.get_bool("media.lyrics").unwrap_or(true) {
                    "开启"
                } else {
                    "关闭"
                }
                .into(),
                toggleable: false,
            },
            SettingRowView {
                key: "media.lyrics_sources".into(),
                label: "歌词源顺序".into(),
                value: config
                    .get_str("media.lyrics_sources")
                    .unwrap_or("kugou,netease,lrclib")
                    .into(),
                toggleable: false,
            },
        ],
        4 => vec![
            SettingRowView {
                key: "stocks.interval".into(),
                label: "行情刷新间隔".into(),
                value: format!("{} 秒", config.get_u64("stocks.interval").unwrap_or(5)),
                toggleable: false,
            },
            SettingRowView {
                key: "stocks.pct_alert".into(),
                label: "涨跌幅异动提醒阈值".into(),
                value: format!("±{:.1}%", config.get_f64("stocks.pct_alert").unwrap_or(3.0)),
                toggleable: false,
            },
        ],
        5 => vec![
            SettingRowView {
                key: "weather.city".into(),
                label: "当前城市".into(),
                value: config.get_str("weather.city").unwrap_or("上海").into(),
                toggleable: false,
            },
            SettingRowView {
                key: "weather.interval_min".into(),
                label: "自动刷新周期".into(),
                value: format!(
                    "{} 分钟",
                    config.get_u64("weather.interval_min").unwrap_or(15)
                ),
                toggleable: false,
            },
        ],
        6 => settings_input::translation_rows(config),
        8 => vec![
            SettingRowView {
                key: "knowledge.vault".into(),
                label: "Obsidian 仓库路径".into(),
                value: config
                    .get_str("knowledge.vault")
                    .unwrap_or("未配置")
                    .to_owned(),
                toggleable: false,
            },
            SettingRowView {
                key: "knowledge.auto_upload".into(),
                label: "自动上传整理".into(),
                value: if config.get_bool("knowledge.auto_upload").unwrap_or(true) {
                    "开启"
                } else {
                    "关闭"
                }
                .into(),
                toggleable: true,
            },
        ],
        10 => vec![
            SettingRowView {
                key: "about.version".into(),
                label: "版本".into(),
                value: settings.version_label.clone(),
                toggleable: false,
            },
            SettingRowView {
                key: "about.gpu".into(),
                label: "当前渲染显卡".into(),
                value: gpu_label,
                toggleable: false,
            },
            SettingRowView {
                key: "about.custom_build".into(),
                label: "更新保护 (CUSTOM_BUILD)".into(),
                value: if settings.custom_build {
                    "已启用"
                } else {
                    "未启用"
                }
                .into(),
                toggleable: false,
            },
        ],
        _ => vec![SettingRowView {
            key: "config.path".into(),
            label: "配置文件".into(),
            value: "config.json (热重载)".into(),
            toggleable: false,
        }],
    };
}

fn apply_setting_toggle(
    key: &str,
    config: &mut Config,
    config_path: &PathBuf,
    theme: &mut ThemeState,
    geom: &mut IslandGeometry,
    window: &IslandWindow,
    passthrough: &mut bool,
) {
    match key {
        "island.theme" => {
            let next = match theme.mode() {
                ThemeMode::Auto => ("light", ThemeMode::Light),
                ThemeMode::Light => ("dark", ThemeMode::Dark),
                ThemeMode::Dark => ("rouge", ThemeMode::Rouge),
                ThemeMode::Rouge => ("sky", ThemeMode::Sky),
                ThemeMode::Sky => ("auto", ThemeMode::Auto),
            };
            config.set("island.theme", serde_json::json!(next.0));
            theme.set_mode(next.1);
        }
        "island.motion" => {
            let next = match geom.motion_mode {
                MotionMode::Full => ("standard", MotionMode::Standard),
                MotionMode::Standard => ("quiet", MotionMode::Quiet),
                MotionMode::Quiet => ("full", MotionMode::Full),
            };
            config.set("island.motion", serde_json::json!(next.0));
            geom.motion_mode = next.1;
        }
        "island.expand_mode" => {
            let next = match config.get_str("island.expand_mode").unwrap_or("hover") {
                "hover" => "always",
                "always" => "never",
                _ => "hover",
            };
            config.set("island.expand_mode", serde_json::json!(next));
            config.set("island.pinned", serde_json::json!(next == "always"));
        }
        "island.exclude_from_capture" => {
            let next = !config
                .get_bool("island.exclude_from_capture")
                .unwrap_or(false);
            config.set("island.exclude_from_capture", serde_json::json!(next));
            let _ = window.set_exclude_from_capture(next);
        }
        "island.passthrough" => {
            *passthrough = !*passthrough;
            config.set("island.passthrough", serde_json::json!(*passthrough));
            window.set_passthrough(*passthrough);
        }
        "knowledge.auto_upload" => {
            let next = !config.get_bool("knowledge.auto_upload").unwrap_or(true);
            config.set("knowledge.auto_upload", serde_json::json!(next));
        }
        _ => return,
    }
    let _ = config.save(config_path);
}

fn extract_launcher_tiles(config: &Config) -> Vec<LauncherTileView> {
    config
        .get("launcher")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let name = item.get("name")?.as_str()?.to_owned();
                    let path = item.get("path")?.as_str()?.to_owned();
                    Some(LauncherTileView { name, path })
                })
                .collect()
        })
        .unwrap_or_default()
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

fn notification_target<'a>(config: &'a Config, kind: &str) -> Option<&'a str> {
    config
        .get_str(&format!("notify.open.{kind}"))
        .filter(|path| !path.trim().is_empty())
        .or_else(|| match kind {
            "qq" => Some("QQ.exe"),
            "wechat" => Some("Weixin.exe"),
            "mail" => Some("thunderbird.exe"),
            "feishu" => Some("Feishu.exe"),
            "dingtalk" => Some("DingTalk.exe"),
            "dsh" => Some("DeepSeek.exe"),
            _ => None,
        })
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

fn compute_window_origin(
    work: RectF,
    win_w: f32,
    win_h: f32,
    edge: Edge,
    pos_frac: f32,
) -> (f32, f32) {
    match edge {
        Edge::Top => (work.x + (work.w - win_w) * pos_frac, work.y),
        Edge::Bottom => (
            work.x + (work.w - win_w) * pos_frac,
            work.y + work.h - win_h,
        ),
        Edge::Left => (work.x, work.y + (work.h - win_h) * pos_frac),
        Edge::Right => (
            work.x + work.w - win_w,
            work.y + (work.h - win_h) * pos_frac,
        ),
    }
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
