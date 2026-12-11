use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use tracing::{info, warn};
use wisland_core::config::Config;
use wisland_core::shape::{Edge, PointF, RectF};
use wisland_core::state::{BREATH_BAND, IslandGeometry, IslandMode, NAV_H, PAD, WIN_H, WIN_W};
use wisland_core::theme::{Glyphs, MotionMode, ThemeMode, ThemeState, kind_color, kind_light_color};
use wisland_knowledge::{KnowledgeStore, TaskState};
use wisland_render::{
    ActivityBanner, CardTone, ClipboardCardView, CompactRenderState, CompactViewMode,
    ExpandedRenderState, GlassFrame, GpuPreference, KnowledgeCardView, LauncherTileView,
    LiquidGlassRenderer, MessageHistoryRow, PageKey, SettingRowView, layout_expanded_hit_zones,
    layout_settings_hit_zones,
};
use wisland_win32::tray::{
    CMD_EXIT, CMD_THEME_AUTO, CMD_THEME_DARK, CMD_THEME_LIGHT, CMD_THEME_ROUGE, CMD_THEME_SKY,
    CMD_TOGGLE_EXPAND, CMD_TOGGLE_PASSTHROUGH,
};
use wisland_win32::{
    AudioEndpoint, ClipboardStore, DirectCompositionHost, HotkeyManager, IslandWindow,
    MediaController, MouseButton, ToastApp, TrayIcon, TrayMenuItem, WinEvent, WpnDbPoller,
    capture_screen_region, discover_clash_endpoint, expand_env_vars, process_working_set_mb,
    query_foreground_state, query_radios, read_clipboard_text, send_ctrl_v, write_clipboard_text,
};

const HOTKEY_TOGGLE_ID: i32 = 1;
const HOTKEY_CLIPBOARD_ID: i32 = 2;
const HOTKEY_TRANSLATE_ID: i32 = 3;
const EXPANDED_CONTENT_H: f32 = 340.0;
const DRAG_SLOP: f32 = 8.0;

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
    if let Some(clash_dir) = config.get_str("clash.config_dir") {
        let dir = PathBuf::from(expand_env_vars(clash_dir));
        if discover_clash_endpoint(&dir).is_some() {
            info!(?dir, "discovered Clash controller endpoint");
        }
    }

    let (init_w, init_h) = compact.size_hint();
    let bounds = RectF {
        x: 0.0,
        y: 0.0,
        w: win_w,
        h: win_h,
    };
    let mut geom = IslandGeometry::new(bounds, edge, 0.5, init_w * scale, init_h * scale);
    geom.motion_mode = isl_cfg.motion;
    let mut theme = ThemeState::new(isl_cfg.theme);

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
        use_backdrop: isl_cfg.exclude_from_capture,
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
        "Wisland M3 ready"
    );

    if benchmark_mode {
        println!(
            "BENCHMARK cold_start_ms={cold_start_ms:.2} rss_mb={rss_mb:.2} gpu=\"{}\"",
            renderer.adapter_name()
        );
        hotkeys.unregister_all(window.hwnd());
        return;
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

    let knowledge_db = PathBuf::from("data/knowledge/knowledge.db");
    let knowledge_store = knowledge_db
        .parent()
        .map(std::fs::create_dir_all)
        .and_then(|_| KnowledgeStore::open(&knowledge_db).ok());
    if let Some(store) = &knowledge_store {
        sync_knowledge_views(store, &mut expanded);
    }

    let auto_cycle_s = config.get_u64("island.auto_cycle_s").unwrap_or(30);
    let hide_fullscreen = config.get_bool("island.hide_fullscreen").unwrap_or(false);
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
                        geom.set_expanded(!geom.expanded, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                    HOTKEY_CLIPBOARD_ID => {
                        expanded.active_tab = PageKey::Clipboard;
                        geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                    HOTKEY_TRANSLATE_ID => {
                        expanded.active_tab = PageKey::Translate;
                        if let Some(txt) = read_clipboard_text() {
                            expanded.translate.source_text = txt;
                        }
                        geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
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
                WinEvent::MouseWheel { delta } if !geom.expanded => {
                    base_view = cycle_compact_view(base_view, delta >= 0.0);
                    last_cycle = now;
                    dirty = true;
                }
                WinEvent::MouseDown {
                    button: MouseButton::Left,
                    logical,
                    ..
                } => {
                    press_origin = Some(logical);
                    drag_offset = PointF::new(geom.cx.x - logical.x, geom.cy.x - logical.y);
                    dragging = false;
                }
                WinEvent::MouseMove { logical, .. } => {
                    if let Some(origin) = press_origin {
                        let dist = (logical.x - origin.x).hypot(logical.y - origin.y);
                        if !dragging && dist >= DRAG_SLOP {
                            dragging = true;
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
                        geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                }
                WinEvent::MouseUp {
                    button: MouseButton::Left,
                    logical,
                    ..
                } => {
                    if dragging {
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
                                    expanded.translate.source_text = txt;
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
                    if geom.expanded && !dragging && isl_cfg.expand_mode == "hover" {
                        geom.set_expanded(false, EXPANDED_CONTENT_H * scale);
                        expanded.hover_tab = None;
                        dirty = true;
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

            // Clipboard monitor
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

            // Portable WPN notification polling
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
                use_backdrop: isl_cfg.exclude_from_capture,
                compact: if geom.expanded { None } else { Some(&compact) },
                compact_alpha: if geom.expanded { 0.0 } else { 1.0 },
                expanded: if geom.expanded { Some(&expanded) } else { None },
                expanded_alpha: if geom.expanded { 1.0 } else { 0.0 },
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
            time_label: if item.pinned { "已置顶".into() } else { "点击粘贴".into() },
        })
        .collect();
}

fn sync_knowledge_views(store: &KnowledgeStore, expanded: &mut ExpandedRenderState) {
    let Ok(tasks) = store.list_active(None, None) else {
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
                title: if t.name.is_empty() { "未命名材料".into() } else { t.name },
                preview: preview_src.chars().take(44).collect(),
                kind_label: t.kind,
                state_label: state.label().into(),
                state_tone: tone,
                tags: t.user_tags,
            }
        })
        .collect();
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
                value: gpu_label.to_owned(),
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
