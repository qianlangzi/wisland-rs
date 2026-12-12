use std::{path::PathBuf, time::Instant};

use wisland_core::{config::Config, shape::RectF, spring::Spring, theme::Palette};
use wisland_render::{
    LiquidGlassRenderer, PopupItem, PopupPosition,
    popup::{MAX_POPUPS, POPUP_DURATION_S, POPUP_FADE_OUT_S},
    popup_slot_rect,
};
use wisland_win32::{DirectCompositionHost, IslandWindow, MouseButton, WinEvent};

pub struct DesktopPopups {
    windows: Vec<DesktopPopup>,
    position: PopupPosition,
    scale: f32,
    work: RectF,
    screen_dpi: f32,
    exclude_from_capture: bool,
}

struct DesktopPopup {
    surface: LiquidGlassRenderer,
    _composition: DirectCompositionHost,
    window: IslandWindow,
    last_tick: Instant,
    item: PopupItem,
    enter_spring: Spring,
    y_spring: Spring,
    hold_elapsed: f32,
    exiting: bool,
    vanish_elapsed: f32,
    dirty: bool,
}

impl DesktopPopups {
    pub fn configured(config: &Config, work: RectF, screen_dpi: f32) -> Option<Self> {
        config
            .get_bool("notify.popup.enabled")
            .unwrap_or(true)
            .then(|| Self {
                windows: Vec::new(),
                position: PopupPosition::from_str_lossy(
                    config.get_str("notify.popup.position").unwrap_or_default(),
                ),
                scale: config.get_u64("notify.popup.size").unwrap_or(100) as f32 / 100.0,
                work,
                screen_dpi,
                exclude_from_capture: config.island().exclude_from_capture,
            })
    }

    pub fn show(&mut self, renderer: &LiquidGlassRenderer, mut item: PopupItem, now: Instant) {
        let rect = popup_slot_rect(self.work, self.position, self.scale, 0);
        item.from_bottom = self.position.is_bottom();
        item.age_s = 0.0;
        item.enter = 0.0;
        item.vanish = 0.0;
        item.hovered = false;
        let create = || -> Result<DesktopPopup, Box<dyn std::error::Error>> {
            let window = IslandWindow::new(rect.w, rect.h, "Wisland 通知")?;
            window.set_position(
                (rect.x * self.screen_dpi).round() as i32,
                (rect.y * self.screen_dpi).round() as i32,
            );
            let _ = window.set_exclude_from_capture(self.exclude_from_capture);
            let (width, height) = window.physical_size();
            let composition = DirectCompositionHost::new(window.hwnd())?;
            let surface =
                unsafe { renderer.popup_surface(composition.visual_ptr(), width, height)? };
            composition.commit()?;
            window.show();
            let mut enter_spring = Spring::new(0.0, 360.0, 0.72, 0.002);
            enter_spring.to(1.0, None, None);
            let y_spring = Spring::new(rect.y, 320.0, 0.80, 0.25);
            Ok(DesktopPopup {
                surface,
                _composition: composition,
                window,
                last_tick: now,
                item,
                enter_spring,
                y_spring,
                hold_elapsed: 0.0,
                exiting: false,
                vanish_elapsed: 0.0,
                dirty: true,
            })
        };
        match create() {
            Ok(popup) => {
                self.windows.insert(0, popup);
                self.windows.truncate(MAX_POPUPS);
            }
            Err(error) => tracing::warn!(%error, "could not open notification popup"),
        }
    }

    /// Advances all popup animations and events. Returns `true` when any popup is
    /// actively animating so the caller can keep high-refresh frame pacing.
    pub fn update(&mut self, palette: &Palette, now: Instant, mut open: impl FnMut(&str)) -> bool {
        let mut index = 0;
        let mut animating = false;
        self.windows.retain_mut(|popup| {
            let dt = now
                .saturating_duration_since(popup.last_tick)
                .as_secs_f32()
                .clamp(0.0, 0.05);
            popup.last_tick = now;

            for event in popup.window.pump_events() {
                match event {
                    WinEvent::MouseMove { .. } => {
                        if !popup.exiting && !popup.item.hovered {
                            popup.item.hovered = true;
                            popup.dirty = true;
                        }
                    }
                    WinEvent::MouseLeave => {
                        if popup.item.hovered {
                            popup.item.hovered = false;
                            if !popup.exiting {
                                popup.hold_elapsed = 0.0;
                            }
                            popup.dirty = true;
                        }
                    }
                    WinEvent::MouseUp {
                        button: MouseButton::Left,
                        ..
                    } => {
                        open(&popup.item.kind);
                        return false;
                    }
                    WinEvent::DpiChanged { scale } => {
                        let (width, height) = popup.window.physical_size();
                        popup.surface.resize(width, height, scale);
                        popup.dirty = true;
                    }
                    _ => {}
                }
            }

            // Entrance spring + opacity ramp
            let prev_opacity = popup.item.opacity();
            popup.item.age_s += dt;
            if !popup.enter_spring.is_at_rest() {
                popup.enter_spring.step(dt);
                popup.item.enter = popup.enter_spring.x;
                popup.dirty = true;
                animating = true;
            } else if (popup.item.enter - popup.enter_spring.x).abs() > 0.001 {
                popup.item.enter = popup.enter_spring.x;
                popup.dirty = true;
            }
            if (popup.item.opacity() - prev_opacity).abs() > 0.001 {
                popup.dirty = true;
                animating = true;
            }

            // Hold countdown (paused while hovered) & smooth vanish exit
            if !popup.exiting {
                if !popup.item.hovered {
                    popup.hold_elapsed += dt;
                    if popup.hold_elapsed >= POPUP_DURATION_S {
                        popup.exiting = true;
                        popup.item.hovered = false;
                        popup.dirty = true;
                    }
                }
            } else {
                popup.vanish_elapsed += dt;
                popup.item.vanish = (popup.vanish_elapsed / POPUP_FADE_OUT_S).clamp(0.0, 1.0);
                popup.dirty = true;
                animating = true;
                if popup.item.is_expired() {
                    return false;
                }
            }

            // Smooth vertical stack glide when another popup enters or leaves
            let target = popup_slot_rect(self.work, self.position, self.scale, index);
            if (popup.y_spring.target - target.y).abs() > 0.25 {
                popup.y_spring.to(target.y, None, None);
            }
            if !popup.y_spring.is_at_rest() {
                popup.y_spring.step(dt);
                animating = true;
            }
            let origin = (
                (target.x * self.screen_dpi).round() as i32,
                (popup.y_spring.x * self.screen_dpi).round() as i32,
            );
            if popup.window.screen_origin() != origin {
                popup.window.set_position(origin.0, origin.1);
            }
            index += 1;

            if popup.dirty {
                let local = RectF {
                    x: 0.0,
                    y: 0.0,
                    w: target.w,
                    h: target.h,
                };
                if let Err(error) = popup.surface.render_popup(
                    local,
                    popup.window.dpi_scale(),
                    palette,
                    &popup.item,
                ) {
                    tracing::warn!(%error, "could not render notification popup");
                    return false;
                }
                popup.dirty = false;
            }
            true
        });
        animating
    }
}

pub fn dsh_sessions_dir(config: &Config) -> Option<PathBuf> {
    let configured = config
        .get_str("dsh.sessions_dir")
        .unwrap_or_default()
        .trim();
    if configured.is_empty() {
        std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".dsh/sessions"))
    } else {
        Some(PathBuf::from(wisland_win32::expand_env_vars(configured)))
    }
}
