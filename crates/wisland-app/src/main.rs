use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tracing::{info, warn};
use wisland_core::config::Config;
use wisland_core::shape::{Edge, PointF, RectF};
use wisland_core::state::{BREATH_BAND, IslandGeometry, IslandMode, WIN_H, WIN_W};
use wisland_core::theme::{ThemeMode, ThemeState, kind_light_color};
use wisland_render::pipeline::{GlassFrame, GpuPreference, LiquidGlassRenderer};
use wisland_win32::tray::{
    CMD_EXIT, CMD_THEME_AUTO, CMD_THEME_DARK, CMD_THEME_LIGHT, CMD_THEME_ROUGE, CMD_THEME_SKY,
    CMD_TOGGLE_EXPAND, CMD_TOGGLE_PASSTHROUGH,
};
use wisland_win32::{
    DirectCompositionHost, HotkeyManager, IslandWindow, MouseButton, TrayIcon, TrayMenuItem,
    WinEvent, capture_screen_region, process_working_set_mb,
};

const HOTKEY_TOGGLE_ID: i32 = 1;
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
    let config = Config::load_or_default(&config_path);
    let isl_cfg = config.island();

    let scale = (isl_cfg.scale as f32).clamp(0.5, 2.5);
    let win_w = WIN_W * scale;
    let win_h = WIN_H * scale;
    let edge = isl_cfg.edge;
    let pos_frac = (isl_cfg.pos as f32).clamp(0.0, 1.0);

    let window = IslandWindow::new(win_w, win_h, "wisland").expect("failed to create Win32 window");
    window.set_keep_on_top(isl_cfg.keep_on_top);
    window.set_passthrough(isl_cfg.passthrough);
    let _ = window.set_exclude_from_capture(isl_cfg.exclude_from_capture);

    // Position window along the configured edge of the primary monitor.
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
        LiquidGlassRenderer::new_for_composition_visual(dcomp.visual_ptr(), phys_w, phys_h, gpu_pref)
    }
    .expect("wgpu DirectComposition renderer init failed");
    dcomp.commit().expect("DirectComposition commit failed");

    let bounds = RectF {
        x: 0.0,
        y: 0.0,
        w: win_w,
        h: win_h,
    };
    let mut geom = IslandGeometry::new(bounds, edge, 0.5, 180.0 * scale, 36.0 * scale);
    geom.motion_mode = isl_cfg.motion;
    let mut theme = ThemeState::new(isl_cfg.theme);

    // Shared hit-test state updated whenever geometry changes.
    let hit_geom = Arc::new(Mutex::new(geom.clone()));
    {
        let hit_geom = Arc::clone(&hit_geom);
        window.set_hit_test(Arc::new(move |pt: PointF| {
            hit_geom.lock().map(|g| g.hit_test(pt)).unwrap_or(false)
        }));
    }

    // Register global hotkey + system tray (skip tray in short benchmark runs).
    let mut hotkeys = HotkeyManager::default();
    if let Some(toggle_spec) = config.get_str("hotkeys.toggle") {
        let _ = hotkeys.register(window.hwnd(), HOTKEY_TOGGLE_ID, toggle_spec);
    }
    let _tray = if !benchmark_mode {
        TrayIcon::new(&window, "Wisland (Rust)", default_tray_items()).ok()
    } else {
        None
    };

    window.show();

    // Render first frame immediately and measure cold start.
    let paths = geom.build_paths();
    let body_rect = body_bounds(&geom);
    let first_frame = GlassFrame {
        viewport_logical: (win_w, win_h),
        body_rect,
        paths: &paths,
        palette: *theme.palette(),
        edge: geom.edge,
        breath_color: kind_light_color("feishu"),
        breath_alpha: geom.breath_alpha.x,
        breath_band_px: breath_band_px(&geom),
        use_backdrop: isl_cfg.exclude_from_capture,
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
        "Wisland M1 ready"
    );

    if benchmark_mode {
        println!(
            "BENCHMARK cold_start_ms={cold_start_ms:.2} rss_mb={rss_mb:.2} gpu=\"{}\"",
            renderer.adapter_name()
        );
        hotkeys.unregister_all(window.hwnd());
        return;
    }

    // Interactive event & demand-driven 120fps render loop.
    let mut running = true;
    let mut passthrough = isl_cfg.passthrough;
    let mut last_tick = Instant::now();
    let mut last_capture = Instant::now() - Duration::from_secs(10);
    let mut last_sig: u64 = 0;
    let mut dirty = true;

    let mut press_origin: Option<PointF> = None;
    let mut drag_offset: PointF = PointF::new(0.0, 0.0);
    let mut dragging = false;

    let blur_interval = Duration::from_secs_f64(1.0 / isl_cfg.blur_fps.max(1) as f64);

    while running {
        let now = Instant::now();
        let dt = (now - last_tick).as_secs_f32().clamp(0.001, 0.05);
        last_tick = now;

        for ev in window.pump_events() {
            match ev {
                WinEvent::Quit => running = false,
                WinEvent::Hotkey { id } if id == HOTKEY_TOGGLE_ID => {
                    geom.set_expanded(!geom.expanded, EXPANDED_CONTENT_H * scale);
                    dirty = true;
                }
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
                    } else if !geom.expanded
                        && isl_cfg.expand_mode == "hover"
                        && geom.mode == IslandMode::Anchored
                        && geom.hit_test(logical)
                    {
                        geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                }
                WinEvent::MouseUp {
                    button: MouseButton::Left,
                    ..
                } => {
                    if dragging {
                        geom.end_drag();
                        dirty = true;
                    } else if press_origin.is_some() {
                        geom.set_expanded(!geom.expanded, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                    press_origin = None;
                    dragging = false;
                }
                WinEvent::MouseLeave => {
                    if geom.expanded && !dragging && isl_cfg.expand_mode == "hover" {
                        geom.set_expanded(false, EXPANDED_CONTENT_H * scale);
                        dirty = true;
                    }
                }
                WinEvent::DpiChanged { .. } => {
                    let (pw, ph) = window.physical_size();
                    renderer.resize(pw, ph);
                    dirty = true;
                }
                WinEvent::Wake => {
                    geom.set_expanded(true, EXPANDED_CONTENT_H * scale);
                    dirty = true;
                }
                _ => {}
            }
        }

        // Periodic backdrop sampling (only when exclude_from_capture is true to prevent recording flicker).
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
                body_rect: body_bounds(&geom),
                paths: &paths,
                palette: *theme.palette(),
                edge: geom.edge,
                breath_color: kind_light_color("feishu"),
                breath_alpha: geom.breath_alpha.x,
                breath_band_px: breath_band_px(&geom),
                use_backdrop: isl_cfg.exclude_from_capture,
            };
            if let Err(err) = renderer.render_frame(&frame) {
                warn!(%err, "render_frame error");
            }
            dirty = false;
            std::thread::sleep(Duration::from_millis(8)); // ~120fps cap while animating
        } else {
            // Demand-driven idle: 0 GPU redraws, ultra-low CPU wakeup.
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    hotkeys.unregister_all(window.hwnd());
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
