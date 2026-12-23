use std::time::{Duration, Instant};

use tracing::warn;
use wisland_core::shape::PointF;
use wisland_core::state::{EXP_W, IslandMode, MINI_DEPTH, MINI_LENGTH, WIN_H, WIN_W};
use wisland_render::{CompactViewMode, GlassFrame, PageKey};
use wisland_win32::IslandWindow;

use crate::backdrop;
use crate::config_sync::{body_bounds, breath_band_px, viewport_size};
use crate::frame_loop::{AppState, accepts_pointer, compact_pressure};
use crate::workers::AsyncMsg;

pub(crate) struct ProfileSampler {
    limit: Option<Duration>,
    sample_at: Instant,
    sample_cpu: Option<wisland_win32::window::ProcessUsage>,
    loops: u64,
    frames: u64,
    captures: u64,
    pub(crate) foreground_checks: u64,
    pub(crate) volume_reads: u64,
    pub(crate) clipboard_checks: u64,
    pub(crate) hidden_idle: u64,
}

impl ProfileSampler {
    pub(crate) fn new(limit: Option<Duration>) -> Self {
        Self {
            limit,
            sample_at: Instant::now(),
            sample_cpu: limit.and_then(|_| wisland_win32::window::process_usage()),
            loops: 0,
            frames: 0,
            captures: 0,
            foreground_checks: 0,
            volume_reads: 0,
            clipboard_checks: 0,
            hidden_idle: 0,
        }
    }

    pub(crate) fn record_frame(&mut self) {
        self.frames += 1;
    }

    pub(crate) fn record_capture(&mut self) {
        self.captures += 1;
    }

    /// Returns `true` when the profiling time limit has elapsed and the loop should stop.
    pub(crate) fn tick(
        &mut self,
        now: Instant,
        t_start: Instant,
        mode: CompactViewMode,
        expanded: bool,
        active_tab: PageKey,
    ) -> bool {
        let Some(limit) = self.limit else {
            return false;
        };
        let elapsed = now.duration_since(self.sample_at);
        let finished = now.duration_since(t_start) >= limit;
        if elapsed >= Duration::from_secs(1) || finished {
            if let Some(usage) = wisland_win32::window::process_usage() {
                let cpu = self.sample_cpu.map_or(0., |last| {
                    (usage.cpu_seconds - last.cpu_seconds) * 1000.
                        / elapsed.as_secs_f64().max(0.001)
                });
                let (loops, frames, captures) = (self.loops, self.frames, self.captures);
                println!(
                    "PROFILE t={:.2} ws_mib={:.2} private_ws_mib={:.2} commit_mib={:.2} cpu_ms_s={cpu:.2} loops={loops} frames={frames} captures={captures} mode={:?} expanded={} tab={:?} foreground_checks={} volume_reads={} clipboard_checks={} hidden_idle={}",
                    t_start.elapsed().as_secs_f64(),
                    usage.working_set,
                    usage.private_working_set,
                    usage.private_commit,
                    mode,
                    expanded,
                    active_tab,
                    self.foreground_checks,
                    self.volume_reads,
                    self.clipboard_checks,
                    self.hidden_idle,
                );
                self.sample_cpu = Some(usage);
            }
            self.sample_at = now;
            (self.loops, self.frames, self.captures) = (0, 0, 0);
            (
                self.foreground_checks,
                self.volume_reads,
                self.clipboard_checks,
            ) = (0, 0, 0);
            self.hidden_idle = 0;
        }
        if finished {
            return true;
        }
        self.loops += 1;
        false
    }
}

impl<'a> AppState<'a> {
    pub(crate) fn render_and_pace_frame(
        &mut self,
        now: Instant,
        dt: f32,
        fresh_backdrop: Option<wisland_win32::CapturedBackdrop>,
        mini_active: bool,
        animate_media: bool,
        pet_active: bool,
    ) {
        let popups_animating = self.desktop_popups.as_mut().is_some_and(|popups| {
            popups.update(self.theme.palette(), now, |kind| {
                self.activations.request(
                    &self.rt,
                    &self.tx,
                    kind,
                    false,
                    now,
                    crate::config_sync::activation_task(&self.config, kind),
                );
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
        let cursor = IslandWindow::cursor_position()
            .map(|p| PointF::new(p.x / self.placement.dpi, p.y / self.placement.dpi));
        let pressure = if mini_active
            || self.fs_hidden
            || self.geom.expanded
            || self.geom.mode != IslandMode::Anchored
        {
            0.
        } else {
            compact_pressure(&self.geom, cursor, self.pointer_press.is_some())
        };
        if pressure > 0.
            && let Some(point) = self
                .pointer_press
                .as_ref()
                .map(|press| PointF::new(press.screen.x / press.dpi, press.screen.y / press.dpi))
                .or(cursor)
        {
            self.geom.poke_at(point, pressure);
        } else {
            self.geom.poke_to(0.);
        }
        let previous_mode = self.geom.mode;
        let animating = self.geom.step(dt);
        let near_island = cursor.is_some_and(|p| {
            let r = self.geom.body_rect();
            let pad = 48.0 * self.scale;
            p.x >= r.x - pad && p.x <= r.x + r.w + pad && p.y >= r.y - pad && p.y <= r.y + r.h + pad
        });
        let hit_island = near_island
            && cursor.is_some_and(|p| match self.geom.mode {
                IslandMode::Snapping => accepts_pointer(&self.geom, p),
                IslandMode::Anchored => self.geom.hit_test(p),
                IslandMode::Dragging => true,
            });
        // Outside the padded window there is nothing to pass through. Keep it
        // ready for a quick entry and press between two idle cursor samples.
        self.window.set_click_through(
            self.geom.mode != IslandMode::Dragging
                && self.pointer_press.is_none()
                && cursor.is_some()
                && (near_island || self.geom.mode == IslandMode::Snapping)
                && !hit_island,
        );
        let final_geometry_frame = self.geometry_in_motion && !animating;
        self.geometry_in_motion = animating;
        self.previous_animation = animating
            || !self.nav_spring.is_at_rest()
            || !self.cover_hover.is_at_rest()
            || self.secondary_springs.any_active()
            || self.compact_switch_at.is_some()
            || pet_active
            || (animate_media && self.compact.media_playing);
        // Only the software backend resizes the HWND. GPU content is cropped
        // independently, preserving placement, hit testing and backdrop coordinates.
        if let Some(surface) = &mut self.composition {
            self.dirty |= surface
                .policy
                .update(now, self.geom.mode, self.geom.expanded, animating);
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
            && self.placement.resize_window(self.window, center, viewport);
        if resized {
            (self.win_w, self.win_h) = viewport;
            self.dirty = true;
        }
        let motion_frame = animating
            || self.geom.mode != IslandMode::Anchored
            || !self.nav_spring.is_at_rest()
            || self.tab_drag.as_ref().is_some_and(|d| d.active)
            || self.secondary_springs.any_active();
        if motion_frame {
            self.needs_gpu_trim = true;
            self.last_gpu_trim = now;
        } else if (self.needs_gpu_trim
            && now.duration_since(self.last_gpu_trim) >= Duration::from_secs(4))
            || (self.frames_since_trim >= 450
                && now.duration_since(self.last_gpu_trim) >= Duration::from_secs(15))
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
            && !self.fs_hidden
            && !resized
            && (!self.geom.expanded || self.isl_cfg.expand_mode == "always")
            && self.pointer_press.is_none()
            && self.hover_enter_at.is_none()
            && self.hover_leave_at.is_none()
            && self.settings_panel.is_none()
            && !self
                .desktop_popups
                .as_ref()
                .is_some_and(|p| p.has_windows())
            && surface
                .adapter
                .take_if_ready(now, !motion_frame && !self.last_motion_frame)
        {
            match self
                .renderer
                .replacement_for_auto(&self.isl_cfg.font_family)
            {
                Ok(Some(mut next)) => {
                    next.upload_preblurred_backdrop(
                        bd.width,
                        bd.height,
                        &bd.rgba,
                        self.window.dpi_scale(),
                    );
                    replacement = Some(next);
                    self.dirty = true;
                }
                Ok(None) => {}
                Err(error) => warn!(%error, "keeping current display adapter"),
            }
        }
        let redraw = !self.fs_hidden
            && (animating
                || self.dirty
                || previous_mode != self.geom.mode
                || final_geometry_frame
                || self.last_motion_frame != motion_frame);
        if redraw {
            let moved = !resized
                && self
                    .placement
                    .position_window(self.window, center, self.win_w, self.win_h);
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
        self.maybe_capture_backdrop(now, mini_active, motion_frame, final_geometry_frame);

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
            let mini_blend =
                if self.minimized_for_maximize && self.geom.mode == IslandMode::Anchored {
                    wisland_core::spring::smooth(
                        1.0 - ((len - MINI_LENGTH * self.scale).abs() / (16.0 * self.scale))
                            .max((dep - MINI_DEPTH * self.scale).abs() / (8.0 * self.scale)),
                    )
                } else {
                    0.0
                };
            let (cw, _) = self.compact.size_hint_for_edge(self.geom.edge);
            let exp_t = ((self.geom.w.x - cw * self.scale) / ((EXP_W - cw).max(1.0) * self.scale))
                .clamp(0.0, 1.0);
            let compact_alpha = (1.0 - exp_t * 2.5).clamp(0.0, 1.0) * (1.0 - mini_blend);
            let expanded_alpha = ((exp_t - 0.55) / 0.45).clamp(0.0, 1.0);

            self.last_input_rgn.sync(
                self.window,
                &local,
                &paths,
                self.renderer.is_layered(),
                animating,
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
            self.profiler.record_frame();
            self.frames_since_trim = self.frames_since_trim.saturating_add(1);
            self.last_motion_frame = motion_frame;
            let result = if let Some(surface) = &self.composition {
                let size = self.window.physical_size();
                if let Some(mut next) = replacement {
                    match surface.render(&mut next, &frame, size, self.scale) {
                        Ok(()) => {
                            tracing::info!(
                                from = self.renderer.adapter_name(),
                                to = next.adapter_name(),
                                "switched display adapter"
                            );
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
                || self.secondary_springs.any_active()
                || !self.cover_hover.is_at_rest()
                || self.active_slider.is_some();
            self.pace_after_render(now, interactive, mini_active);
        } else {
            self.pace_idle(popups_animating, pet_active, near_island);
        }
    }

    fn maybe_capture_backdrop(
        &mut self,
        now: Instant,
        mini_active: bool,
        motion_frame: bool,
        final_geometry_frame: bool,
    ) {
        // Never start a capture for the previous location after resize or drag.
        let capture_interval =
            if now.duration_since(self.last_background_change) > Duration::from_secs(2) {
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
            && (self.backdrop_needs_refresh
                || now.duration_since(self.last_capture) >= capture_interval)
        {
            self.backdrop_needs_refresh = false;
            self.last_capture = now;
            self.profiler.record_capture();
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
            // A replacement GPU needs a complete texture even for a static desktop.
            // Moving/resizing invalidates last_sig and requests a fresh capture.
            let reusable = (self.has_initial_backdrop
                && self.last_sig != 0
                && !self
                    .composition
                    .as_ref()
                    .is_some_and(|s| s.adapter.pending()))
            .then_some(self.last_sig);
            let tx = self.tx.clone();
            self.rt.spawn_blocking(move || {
                let _ = tx.send(AsyncMsg::Backdrop(view, view.sample(body, dpi, reusable)));
            });
        }
    }

    fn pace_after_render(&self, now: Instant, interactive: bool, mini_active: bool) {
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
    }

    fn pace_idle(&self, popups_animating: bool, pet_active: bool, near_island: bool) {
        if popups_animating {
            std::thread::sleep(Duration::from_millis(8));
        } else {
            let wait = if self.hover_enter_at.is_some()
                || self.hover_leave_at.is_some()
                || self.pointer_press.is_some()
                || near_island
            {
                16
            } else if self.fs_hidden {
                125
            } else if pet_active {
                24
            } else if self.capturing
                || self.geom.expanded
                || self
                    .desktop_popups
                    .as_ref()
                    .is_some_and(|p| p.has_windows())
            {
                40
            } else {
                85
            };
            IslandWindow::wait_for_input(wait);
        }
    }
}
