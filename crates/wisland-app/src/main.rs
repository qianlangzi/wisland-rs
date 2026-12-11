use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use tokio::sync::mpsc;
use tracing::{info, warn};
use wisland_core::config::Config;
use wisland_core::shape::{Edge, PointF, RectF};
use wisland_core::state::{BREATH_BAND, EXP_W, IslandGeometry, IslandMode, NAV_H, PAD, WIN_H, WIN_W};
use wisland_core::theme::{Glyphs, MotionMode, ThemeMode, ThemeState, kind_color, kind_light_color};
use wisland_knowledge::{KnowledgeStore, TaskState};
use wisland_render::{
    ActivityBanner, CardTone, ClipboardCardView, CompactRenderState, CompactViewMode,
    ExpandedRenderState, GlassFrame, GpuPreference, KnowledgeCardView, LauncherTileView,
    LiquidGlassRenderer, MessageHistoryRow, PageKey, SettingRowView, StockRowView,
    layout_expanded_hit_zones, layout_settings_hit_zones,
};
use wisland_services::stocks::StockService;
use wisland_services::translate::{TranslateConfig, TranslateProtocol, TranslateService};
use wisland_services::weather::WeatherSnapshot;
use wisland_win32::tray::{
    CMD_EXIT, CMD_THEME_AUTO, CMD_THEME_DARK, CMD_THEME_LIGHT, CMD_THEME_ROUGE, CMD_THEME_SKY,
    CMD_TOGGLE_EXPAND, CMD_TOGGLE_PASSTHROUGH,
};
use wisland_win32::{
    AudioEndpoint, ClashEndpoint, ClipboardStore, DirectCompositionHost, HotkeyManager,
    IslandWindow, MediaController, MouseButton, ToastApp, TrayIcon, TrayMenuItem, WinEvent,
    WpnDbPoller, capture_screen_region, discover_clash_endpoint, expand_env_vars, launch_app,
    process_working_set_mb, query_foreground_state, query_radios, read_clipboard_text, send_ctrl_v,
    write_clipboard_text,
};

const HOTKEY_TOGGLE_ID: i32 = 1;
const HOTKEY_CLIPBOARD_ID: i32 = 2;
const HOTKEY_TRANSLATE_ID: i32 = 3;
const EXPANDED_CONTENT_H: f32 = 340.0;
const DRAG_SLOP: f32 = 8.0;

enum AsyncMsg {
    Stocks(Vec<StockRowView>),
    Weather {
        temp_text: String,
        condition: String,
        glyph: char,
        details: String,
    },
    Translated(Result<String, String>),
    ClashMode(String),
}

fn main() {
    let t_start = Instant::now();
    let benchmark_mode = std::env::args().any(|a| a == "--benchmark");

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let config_path = PathBuf::from("config.json");
    let mut config = Config::load_or_default(&config_path);
    let mut isl_cfg = config.island();

    let scale = (isl_cfg.scale as f32).clamp(0.5, 2.5);
    let win_w = WIN_W * scale;
    let win_h = WIN_H * scale;
    let edge = isl_cfg.edge;
    let pos_frac = (isl_cfg.pos as f32).clamp(0.0, 1.0);

    let window = IslandWindow::new(win_w, win_h, "wisland").expect("failed to create Win32 window");
    window.set_keep_on_top(isl_cfg.keep_on_top);
    window.set_passthrough(isl_cfg.passthrough);
    let _ = window.set_exclude_from_capture(isl_cfg.exclude_from_capture);

    let work = IslandWindow::primary_monitor_work_rect();
    let dpi = window.dpi_scale();
    let (win_x, win_y) = compute_window_origin(work, win_w, win_h, edge, pos_frac);
    window.set_position((win_x * dpi).round() as i32, (win_y * dpi).round() as i32);

    let dcomp = DirectCompositionHost::new(window.hwnd()).expect("DirectComposition init failed");
    let (phys_w, phys_h) = window.physical_size();

    let gpu_pref = if isl_cfg.gpu_preference.eq_ignore_ascii_case("high_performance") {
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
        let px = (win_x * dpi).round() as i32;
        let py = (win_y * dpi).round() as i32;
        if let Some(bd) = capture_screen_region(px, py, phys_w as i32, phys_h as i32, 8) {
            renderer.upload_backdrop(bd.width, bd.height, &bd.rgba);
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
    if let Some(lang) = config.get_str("translate.target_language") {
        expanded.translate.target_lang = lang.to_owned();
    }
    if let Some(model) = config.get_str("translate.model") {
        expanded.translate.platform_label = model.to_owned();
    }
    if let Some(city) = config.get_str("weather.city") {
        expanded.m4.weather.city = city.to_owned();
    }
    expanded.m4.launcher = extract_launcher_tiles(&config);
    expanded.m4.clash_mode = "rule".into();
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

    let (init_w, init_h) = compact.size_hint();
    let bounds = RectF {
        x: 0.0,
        y: 0.0,
        w: win_w,
        h: win_h,
    };
    let mut geom = IslandGeometry::new(bounds, edge, 0.5, init_w * scale, init_h * scale);
    geom.motion_mode = isl_cfg.motion;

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

    window.show();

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

    // Spawn periodic Stocks poller
    {
        let watchlist = extract_string_list(&config, "stocks.watchlist");
        let interval_s = config.get_u64("stocks.interval").unwrap_or(5).max(3);
        let tx = tx.clone();
        rt.spawn(async move {
            let Ok(svc) = StockService::new() else { return };
            loop {
                if !watchlist.is_empty() {
                    if let Ok(quotes) = svc.fetch_quotes(&watchlist).await {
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
                        let _ = tx.send(AsyncMsg::Stocks(rows));
                    }
                }
                tokio::time::sleep(Duration::from_secs(interval_s)).await;
            }
        });
    }

    // Spawn periodic Open-Meteo Weather poller
    {
        let lat = config.get_f64("weather.lat").unwrap_or(31.2304);
        let lon = config.get_f64("weather.lon").unwrap_or(121.4737);
        let interval_min = config.get_u64("weather.interval_min").unwrap_or(15).max(5);
        let tx = tx.clone();
        rt.spawn(async move {
            let client = reqwest::Client::new();
            let url = format!(
                "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}&current=temperature_2m,relative_humidity_2m,apparent_temperature,wind_speed_10m,weather_code,is_day"
            );
            loop {
                if let Ok(resp) = client.get(&url).send().await {
                    if let Ok(text) = resp.text().await {
                        if let Ok(snap) = WeatherSnapshot::from_open_meteo_json(&text) {
                            let temp_text = format!("{}°", snap.temperature.round() as i32);
                            let glyph = if snap.weather_code == 0 {
                                Glyphs::SUN
                            } else {
                                Glyphs::CLOUD
                            };
                            let details = format!(
                                "体感 {}°  ·  湿度 {}%  ·  风速 {:.1} km/h",
                                snap.apparent_temperature.unwrap_or(0.0).round() as i32,
                                snap.relative_humidity_2m.unwrap_or(0.0).round() as i32,
                                snap.wind_speed_10m.unwrap_or(0.0)
                            );
                            let _ = tx.send(AsyncMsg::Weather {
                                temp_text,
                                condition: weather_code_zh(snap.weather_code as u32).into(),
                                glyph,
                                details,
                            });
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(interval_min * 60)).await;
            }
        });
    }

    // Lazily initialize OS services, ClipboardStore, and KnowledgeStore after first frame.
    let audio = AudioEndpoint::default();
    let media = MediaController::default();
    let media_priority = extract_string_list(&config, "media.priority");
    let mut notify_poller = WpnDbPoller::new(extract_toast_apps(&config));
    let _ = notify_poller.poll();
    let radios = query_radios();
    expanded.m4.wifi_on = radios.wifi.unwrap_or(false);
    expanded.m4.bt_on = radios.bluetooth.unwrap_or(false);

    let clip_path = PathBuf::from("data/clipboard.json");
    let clip_max = config.get_u64("clipboard.max").unwrap_or(10) as usize;
    let mut clip_store = ClipboardStore::load(&clip_path);
    sync_clipboard_views(&clip_store, &mut expanded);

    let knowledge_dir = PathBuf::from("data/knowledge");
    let knowledge_db = knowledge_dir.join("knowledge.db");
    let mut knowledge_store = std::fs::create_dir_all(&knowledge_dir)
        .ok()
        .and_then(|_| KnowledgeStore::open(&knowledge_db).ok());
    if let Some(store) = &knowledge_store {
        sync_knowledge_views(store, &mut expanded);
    }

    let auto_cycle_s = config.get_u64("island.auto_cycle_s").unwrap_or(30);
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
    let mut last_clip_seen = String::new();
    let mut last_vol_key: Option<(u32, bool)> = None;
    let mut activity_until: Option<Instant> = None;
    let mut volume_until: Option<Instant> = None;
    let mut hover_enter_at: Option<Instant> = None;
    let mut hover_leave_at: Option<Instant> = None;
    let mut breath_color = kind_light_color("feishu");
    let mut dirty = true;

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
                AsyncMsg::Stocks(rows) => {
                    expanded.m4.stocks = rows;
                    dirty = true;
                }
                AsyncMsg::Weather {
                    temp_text,
                    condition,
                    glyph,
                    details,
                } => {
                    compact.weather_glyph = Some(glyph);
                    compact.weather_temp = Some(temp_text.clone());
                    expanded.m4.weather.temp_text = temp_text;
                    expanded.m4.weather.condition = condition;
                    expanded.m4.weather.glyph = glyph;
                    expanded.m4.weather.details = details;
                    dirty = true;
                }
                AsyncMsg::Translated(res) => {
                    expanded.translate.busy = false;
                    expanded.translate.result_text = match res {
                        Ok(t) => t,
                        Err(e) => format!("翻译失败：{e}"),
                    };
                    dirty = true;
                }
                AsyncMsg::ClashMode(mode) => {
                    expanded.m4.clash_mode = mode;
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
                        geom.set_expanded(!geom.expanded, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                    HOTKEY_CLIPBOARD_ID => {
                        expanded.active_tab = PageKey::Clipboard;
                        expanded.settings.open = false;
                        geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                    HOTKEY_TRANSLATE_ID => {
                        expanded.active_tab = PageKey::Translate;
                        expanded.settings.open = false;
                        geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
                        if let Some(txt) = read_clipboard_text() {
                            spawn_translation(&rt, &config, txt, &mut expanded, &tx);
                        }
                        dirty = true;
                    }
                    _ => {}
                },
                WinEvent::TrayCommand { id } => match id {
                    CMD_EXIT => running = false,
                    CMD_THEME_AUTO => {
                        theme.set_mode(ThemeMode::Auto);
                        dirty = true;
                    }
                    CMD_THEME_LIGHT => {
                        theme.set_mode(ThemeMode::Light);
                        dirty = true;
                    }
                    CMD_THEME_DARK => {
                        theme.set_mode(ThemeMode::Dark);
                        dirty = true;
                    }
                    CMD_THEME_ROUGE => {
                        theme.set_mode(ThemeMode::Rouge);
                        dirty = true;
                    }
                    CMD_THEME_SKY => {
                        theme.set_mode(ThemeMode::Sky);
                        dirty = true;
                    }
                    CMD_TOGGLE_EXPAND => {
                        geom.set_expanded(!geom.expanded, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                    CMD_TOGGLE_PASSTHROUGH => {
                        passthrough = !passthrough;
                        window.set_passthrough(passthrough);
                    }
                    _ => {}
                },
                WinEvent::FilesDropped(paths) => {
                    let files_dir = knowledge_dir.join("files");
                    let mut added = 0usize;
                    if let Some(store) = &mut knowledge_store {
                        for path in paths {
                            if store.enqueue_file(&path, &files_dir, &[], "").is_ok() {
                                added += 1;
                            }
                        }
                        sync_knowledge_views(store, &mut expanded);
                    }
                    if added > 0 {
                        compact.activity = Some(ActivityBanner {
                            glyph: Glyphs::CHECK,
                            title: format!("已收集 {added} 份材料到知识库"),
                            sub: String::new(),
                            accent: Some(theme.palette().on),
                        });
                        activity_until = Some(now + Duration::from_secs(3));
                        dirty = true;
                    }
                }
                WinEvent::MouseWheel { delta } if !geom.expanded => {
                    base_view = cycle_compact_view(base_view, delta >= 0.0);
                    last_cycle = now;
                    dirty = true;
                }
                WinEvent::MouseDown {
                    button: MouseButton::Right,
                    ..
                } => {
                    window.show_context_menu();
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
                    } else if isl_cfg.expand_mode == "hover"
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
                                    apply_setting_toggle(
                                        &key,
                                        &mut config,
                                        &config_path,
                                        &mut theme,
                                        &mut geom,
                                        &window,
                                        &mut passthrough,
                                    );
                                    isl_cfg = config.island();
                                    sync_settings_rows(&config, &mut expanded.settings);
                                    dirty = true;
                                }
                            } else if zones.hit_settings(logical) {
                                expanded.settings.open = true;
                                sync_settings_rows(&config, &mut expanded.settings);
                                dirty = true;
                            } else if let Some(tab) = zones.hit_tab(logical) {
                                expanded.active_tab = tab;
                                if tab == PageKey::Knowledge {
                                    if let Some(store) = &knowledge_store {
                                        sync_knowledge_views(store, &mut expanded);
                                    }
                                }
                                dirty = true;
                            } else if zones.hit_media_prev(logical) {
                                let _ = media.prev(&media_priority);
                            } else if zones.hit_media_play(logical) {
                                let _ = media.play_pause(&media_priority);
                            } else if zones.hit_media_next(logical) {
                                let _ = media.next(&media_priority);
                            } else if let Some(path) = zones.hit_launcher(logical) {
                                let _ = launch_app(path);
                            } else if let Some(sub) = zones.hit_stock_subtab(logical) {
                                expanded.m4.stock_subtab = sub;
                                dirty = true;
                            } else if let Some(ratio) = zones.hit_volume_ratio(logical) {
                                if audio.set_volume(ratio) {
                                    expanded.volume_pct = (ratio * 100.0).round() as u32;
                                    dirty = true;
                                }
                            } else if let Some(mode) = zones.hit_clash_mode(logical) {
                                expanded.m4.clash_mode = mode.to_owned();
                                if let Some(ep) = clash_endpoint.clone() {
                                    let mode_s = mode.to_owned();
                                    let tx = tx.clone();
                                    rt.spawn(async move {
                                        let client = reqwest::Client::new();
                                        let mut req = client
                                            .patch(format!("{}/configs", ep.base_url))
                                            .json(&serde_json::json!({ "mode": mode_s }));
                                        if !ep.secret.is_empty() {
                                            req = req.bearer_auth(ep.secret);
                                        }
                                        if req.send().await.is_ok() {
                                            let _ = tx.send(AsyncMsg::ClashMode(mode_s));
                                        }
                                    });
                                }
                                dirty = true;
                            } else if let Some(filter) = zones.hit_knowledge_filter(logical) {
                                expanded.knowledge_filter = filter.to_owned();
                                if let Some(store) = &knowledge_store {
                                    sync_knowledge_views(store, &mut expanded);
                                }
                                dirty = true;
                            } else if let Some(clip_id) = zones.hit_clipboard_card(logical) {
                                if let Some(item) =
                                    clip_store.items().iter().find(|c| c.id == clip_id)
                                {
                                    let text = item.text.clone();
                                    geom.set_expanded(false, EXPANDED_CONTENT_H * scale);
                                    if write_clipboard_text(&text) {
                                        send_ctrl_v();
                                    }
                                    dirty = true;
                                }
                            } else if zones.hit_translate_clipboard(logical) {
                                if let Some(txt) = read_clipboard_text() {
                                    spawn_translation(&rt, &config, txt, &mut expanded, &tx);
                                    dirty = true;
                                }
                            }
                        } else {
                            geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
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
                    geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
                    dirty = true;
                }
                _ => {}
            }
        }

        // Apply debounced hover expand & collapse delays (eliminates border flicker).
        if let Some(t) = hover_enter_at {
            if !geom.expanded && now.duration_since(t) >= Duration::from_millis(hover_expand_ms) {
                hover_enter_at = None;
                geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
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
                geom.set_expanded(false, EXPANDED_CONTENT_H * scale);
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

            if hide_fullscreen {
                let fg = query_foreground_state(window.hwnd());
                if fg.is_fullscreen {
                    window.hide();
                } else {
                    window.show();
                }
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

            if let Some(m) = media.poll_state(&media_priority) {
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
                    expanded.m4.media_title = m.title.clone();
                    expanded.m4.media_artist = m.artist.clone();
                    expanded.m4.media_playing = m.playing;
                    expanded.m4.media_progress = if m.duration_s > 0.0 {
                        (m.position_s / m.duration_s).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                    compact.media_title = m.title;
                    compact.media_artist = m.artist;
                    compact.media_playing = m.playing;
                    dirty = true;
                }
            }

            if let Some(txt) = read_clipboard_text() {
                if !txt.trim().is_empty() && txt != last_clip_seen {
                    last_clip_seen = txt.clone();
                    if clip_store.push_text(&txt, clip_max) {
                        let _ = clip_store.save(&clip_path);
                        sync_clipboard_views(&clip_store, &mut expanded);
                        dirty = true;
                    }
                }
            }

            for note in notify_poller.poll() {
                let title = if !note.sender.is_empty() {
                    note.sender
                } else {
                    note.name
                };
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
                expanded.msg_badge_count = compact.badges.len();
                breath_color = kind_light_color(&note.kind);
                geom.breath_alpha.to(1.0, Some(120.0), Some(0.9));
                compact.pet_surprise = 1.0;
                activity_until = Some(now + Duration::from_secs(4));
                dirty = true;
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
        } else if compact.media_playing && !compact.media_title.is_empty() {
            CompactViewMode::Media
        } else {
            if geom.breath_alpha.target > 0.0 {
                geom.breath_alpha.to(0.0, Some(60.0), Some(1.0));
            }
            base_view
        };
        if resolved_mode != compact.mode {
            compact.mode = resolved_mode;
            if !geom.expanded {
                let (cw, ch) = compact.size_hint();
                geom.w.to(cw * scale, None, None);
                geom.h.to(ch * scale, None, None);
            }
            dirty = true;
        }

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
            let px = (win_x * window.dpi_scale()).round() as i32;
            let py = (win_y * window.dpi_scale()).round() as i32;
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

        let animating = geom.step(dt);
        if animating || dirty {
            if let Ok(mut guard) = hit_geom.lock() {
                *guard = geom.clone();
            }
            let paths = geom.build_paths();
            // Smooth crossfade based on current width so expanded UI never squishes inside the pill.
            let (cw, _) = compact.size_hint();
            let exp_t = ((geom.w.x - cw * scale) / ((EXP_W - cw).max(40.0) * scale)).clamp(0.0, 1.0);
            let compact_alpha = (1.0 - exp_t * 2.5).clamp(0.0, 1.0);
            let expanded_alpha = ((exp_t - 0.55) / 0.45).clamp(0.0, 1.0);

            let frame = GlassFrame {
                viewport_logical: (win_w, win_h),
                dpi_scale: window.dpi_scale(),
                body_rect: body_bounds(&geom),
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
}

fn spawn_translation(
    rt: &tokio::runtime::Runtime,
    config: &Config,
    text: String,
    expanded: &mut ExpandedRenderState,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) {
    expanded.translate.source_text = text.clone();
    expanded.translate.busy = true;
    expanded.translate.result_text = "正在翻译…".into();
    let cfg = TranslateConfig {
        protocol: match config.get_str("translate.custom_protocol").unwrap_or("openai") {
            "anthropic" => TranslateProtocol::Anthropic,
            "gemini" => TranslateProtocol::Gemini,
            _ => TranslateProtocol::OpenAi,
        },
        base_url: config
            .get_str("translate.base_url")
            .unwrap_or("https://api.deepseek.com")
            .to_owned(),
        model: config
            .get_str("translate.model")
            .unwrap_or("deepseek-chat")
            .to_owned(),
        api_key: config.get_str("translate.api_key").unwrap_or("").to_owned(),
        target_lang: config
            .get_str("translate.target_language")
            .unwrap_or("简体中文")
            .to_owned(),
        extra_headers: BTreeMap::new(),
    };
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

fn weather_code_zh(code: u32) -> &'static str {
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
    expanded.clipboard_cards = store
        .items()
        .iter()
        .take(6)
        .map(|item| ClipboardCardView {
            id: item.id.clone(),
            preview: item.text.chars().take(48).collect(),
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
    let Ok(tasks) = store.list_active(None, kind_filter) else {
        return;
    };
    expanded.knowledge_cards = tasks
        .into_iter()
        .take(6)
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
                state_label: state.label().into(),
                state_tone: tone,
                tags: t.user_tags,
            }
        })
        .collect();
}

fn sync_settings_rows(
    config: &Config,
    settings: &mut wisland_render::SettingsViewState,
) {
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
                value: if isl.exclude_from_capture { "开启" } else { "关闭" }.into(),
                toggleable: true,
            },
            SettingRowView {
                key: "island.passthrough".into(),
                label: "鼠标穿透模式".into(),
                value: if isl.passthrough { "开启" } else { "关闭" }.into(),
                toggleable: true,
            },
        ],
        1 => vec![
            SettingRowView {
                key: "hotkeys.toggle".into(),
                label: "展开 / 收起灵动岛".into(),
                value: config.get_str("hotkeys.toggle").unwrap_or("Ctrl+Alt+I").into(),
                toggleable: false,
            },
            SettingRowView {
                key: "hotkeys.translate".into(),
                label: "翻译剪贴板".into(),
                value: config.get_str("hotkeys.translate").unwrap_or("Ctrl+Alt+J").into(),
                toggleable: false,
            },
            SettingRowView {
                key: "hotkeys.clipboard".into(),
                label: "打开剪贴板".into(),
                value: config.get_str("hotkeys.clipboard").unwrap_or("Ctrl+Alt+V").into(),
                toggleable: false,
            },
        ],
        2 => vec![
            SettingRowView {
                key: "media.lyrics".into(),
                label: "显示同步歌词".into(),
                value: if config.get_bool("media.lyrics").unwrap_or(true) { "开启" } else { "关闭" }.into(),
                toggleable: false,
            },
            SettingRowView {
                key: "media.lyrics_sources".into(),
                label: "歌词源顺序".into(),
                value: config.get_str("media.lyrics_sources").unwrap_or("kugou,netease,lrclib").into(),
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
                value: format!("{} 分钟", config.get_u64("weather.interval_min").unwrap_or(15)),
                toggleable: false,
            },
        ],
        6 => vec![
            SettingRowView {
                key: "translate.model".into(),
                label: "翻译模型".into(),
                value: config.get_str("translate.model").unwrap_or("deepseek-flash").into(),
                toggleable: false,
            },
            SettingRowView {
                key: "translate.target_language".into(),
                label: "目标语言".into(),
                value: config.get_str("translate.target_language").unwrap_or("简体中文").into(),
                toggleable: false,
            },
        ],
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
                value: if settings.custom_build { "已启用" } else { "未启用" }.into(),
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
        }
        "island.exclude_from_capture" => {
            let next = !config.get_bool("island.exclude_from_capture").unwrap_or(false);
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
