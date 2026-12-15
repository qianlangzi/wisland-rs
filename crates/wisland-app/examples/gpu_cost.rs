//! Repeatable Direct2D workload. Run with cargo run -p wisland-app --example gpu_cost.
//! Pass --warp for WARP or --software for layered drawing. Uses a hidden window and synthetic data.
//! Presentation is vsynced on the GPU only. Compare CPU time, not just wall time.
use wisland_core::{
    shape::{Edge, RectF, anchored_path},
    state::IslandPaths,
    theme::{ThemeMode, ThemeState},
};
use wisland_render::{
    CompactRenderState, CompactViewMode, GlassFrame, GpuPreference, LiquidGlassRenderer,
};
use wisland_win32::{DirectCompositionHost, IslandWindow, process_working_set_mb};
fn main() {
    wisland_win32::enable_per_monitor_dpi();
    let software = std::env::args().any(|arg| arg == "--software");
    let window = if software {
        IslandWindow::new_layered(660., 128., "Software cost", false)
    } else {
        IslandWindow::new(660., 128., "Composition cost")
    }
    .unwrap();
    let host = (!software).then(|| DirectCompositionHost::new(window.hwnd()).unwrap());
    let (w, h) = window.physical_size();
    let mut renderer = if let Some(host) = &host {
        unsafe {
            LiquidGlassRenderer::new_for_composition_visual(
                host.visual_ptr(),
                w,
                h,
                if std::env::args().any(|arg| arg == "--warp") {
                    GpuPreference::Software
                } else if std::env::args().any(|arg| arg == "--high-perf") {
                    GpuPreference::HighPerformance
                } else if std::env::args().any(|arg| arg == "--auto") {
                    GpuPreference::Auto
                } else {
                    GpuPreference::LowPower
                },
                "",
            )
        }
    } else {
        LiquidGlassRenderer::new_layered(window.hwnd(), w, h, "")
    }
    .unwrap();
    let rect = RectF {
        x: 160.,
        y: 0.,
        w: 340.,
        h: 36.,
    };
    let paths = IslandPaths {
        body: anchored_path(rect, Edge::Top, 12., 18.),
        neck: None,
        drip: None,
    };
    let empty = IslandPaths::default();
    let palette = *ThemeState::new(ThemeMode::Dark).palette();
    let mut compact = CompactRenderState {
        mode: CompactViewMode::Media,
        media_title: "Song".into(),
        media_playing: true,
        can_play_pause: true,
        bars: [0.25, 0.85, 0.42, 0.73],
        ..Default::default()
    };
    let mut data = vec![255; 165 * 32 * 4];
    renderer.upload_backdrop(165, 32, &data);
    if let Some(host) = &host {
        host.commit().unwrap();
    }
    for (stage, label) in [
        "clear",
        "glass",
        "caption",
        "music",
        "blur",
        "updated backdrop",
    ]
    .iter()
    .enumerate()
    {
        let start = std::time::Instant::now();
        let before = wisland_win32::window::process_usage().unwrap();
        for i in 0..180 {
            if stage == 5 && i % 8 == 0 {
                data[2] = i as u8;
                renderer.upload_backdrop(165, 32, &data);
            }
            compact.anim_time_s = i as f32 / 60.;
            compact.media_playing = stage >= 3;
            renderer
                .render_frame(&GlassFrame {
                    viewport_logical: (660., 128.),
                    dpi_scale: window.dpi_scale(),
                    body_rect: rect,
                    paths: if stage == 0 { &empty } else { &paths },
                    palette,
                    edge: Edge::Top,
                    breath_color: palette.text,
                    breath_alpha: 0.,
                    breath_band_px: 0.,
                    use_backdrop: stage >= 4,
                    compact: if stage >= 2 { Some(&compact) } else { None },
                    compact_alpha: 1.,
                    mini_blend: 0.,
                    expanded: None,
                    expanded_alpha: 0.,
                })
                .unwrap();
            if i % 60 == 0 {
                print!(" {:.1}", process_working_set_mb());
            }
            window.pump_events();
        }
        let after = wisland_win32::window::process_usage().unwrap();
        println!(
            " {label} end {:.1} MiB private {:.1} MiB CPU {:.3} ms/frame elapsed {:?}",
            after.working_set,
            after.private_working_set,
            (after.cpu_seconds - before.cpu_seconds) * 1000. / 180.,
            start.elapsed()
        );
    }
    // Exercise the separate driver pool used for resizing the swap chain.
    let dpi = window.dpi_scale();
    let large = (900., 680.);
    for i in 1..=12 {
        for viewport in [large, (660., 128.)] {
            renderer.resize(
                (viewport.0 * dpi).round() as u32,
                (viewport.1 * dpi).round() as u32,
                dpi,
            );
            renderer
                .render_frame(&GlassFrame {
                    viewport_logical: viewport,
                    dpi_scale: dpi,
                    body_rect: rect,
                    paths: &paths,
                    palette,
                    edge: Edge::Top,
                    breath_color: palette.text,
                    breath_alpha: 0.,
                    breath_band_px: 0.,
                    use_backdrop: true,
                    compact: Some(&compact),
                    compact_alpha: 1.,
                    mini_blend: 0.,
                    expanded: None,
                    expanded_alpha: 0.,
                })
                .unwrap();
            window.pump_events();
        }
        let after = wisland_win32::window::process_usage().unwrap();
        println!(
            "resize cycle {i}: {:.1} MiB private {:.1} MiB",
            after.working_set, after.private_working_set
        );
    }
}
