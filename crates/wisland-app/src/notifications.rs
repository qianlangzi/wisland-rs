use std::{path::PathBuf, time::Instant};

use wisland_core::{config::Config, shape::RectF, spring::Spring, theme::Palette};
use wisland_render::{
    LiquidGlassRenderer, PopupItem, PopupPosition,
    popup::{MAX_POPUPS, POPUP_DURATION_S, POPUP_FADE_OUT_S},
    popup_slot_rect,
};
use wisland_win32::{DirectCompositionHost, IslandWindow, MouseButton, WinEvent};

/// A restore hotkey is a toggle. Coalesce repeated clicks while Windows is
/// switching focus, and never wait for another program on the renderer thread.
#[derive(Default)]
pub(crate) struct Activations {
    pending: std::collections::BTreeMap<String, bool>,
    last: Option<(String, Instant)>,
}

impl Activations {
    pub fn request(
        &mut self,
        rt: &tokio::runtime::Runtime,
        tx: &tokio::sync::mpsc::UnboundedSender<crate::AsyncMsg>,
        kind: &str,
        from_page: bool,
        now: Instant,
        action: impl FnOnce() -> bool + Send + 'static,
    ) {
        if let Some(pending) = self.pending.get_mut(kind) {
            *pending |= from_page;
            return;
        }
        if self.last.as_ref().is_some_and(|(key, t)| {
            key == kind && now.saturating_duration_since(*t) < std::time::Duration::from_millis(400)
        }) {
            return;
        }
        self.pending.insert(kind.to_owned(), from_page);
        let tx = tx.clone();
        let key = kind.to_owned();
        rt.spawn(async move {
            let opened = tokio::task::spawn_blocking(action).await.unwrap_or(false);
            let _ = tx.send(crate::AsyncMsg::ActivationDone(key, opened));
        });
    }

    pub fn finish(&mut self, kind: &str, now: Instant) -> bool {
        self.last = Some((kind.to_owned(), now));
        self.pending.remove(kind).unwrap_or(false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotificationAction {
    Show,
    UpgradeFallback,
    Skip,
}

#[derive(Default)]
pub(crate) struct NotificationDeduper {
    last_any: std::collections::BTreeMap<String, Instant>,
    last_fallback: std::collections::BTreeMap<String, Instant>,
    last_rich: std::collections::BTreeMap<String, (String, String, Instant)>,
}

impl NotificationDeduper {
    const FALLBACK_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(8);
    const UPGRADE_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);
    const DUPLICATE_TOAST_WINDOW: std::time::Duration = std::time::Duration::from_secs(3);

    pub(crate) fn classify(
        &mut self,
        kind: &str,
        is_fallback: bool,
        title: &str,
        body: &str,
        now: Instant,
    ) -> NotificationAction {
        if is_fallback {
            if self
                .last_any
                .get(kind)
                .is_some_and(|prev| now.saturating_duration_since(*prev) < Self::FALLBACK_COOLDOWN)
            {
                return NotificationAction::Skip;
            }
            self.last_any.insert(kind.to_owned(), now);
            self.last_fallback.insert(kind.to_owned(), now);
            return NotificationAction::Show;
        }
        if self.last_rich.get(kind).is_some_and(|(t, b, prev)| {
            t == title
                && b == body
                && now.saturating_duration_since(*prev) < Self::DUPLICATE_TOAST_WINDOW
        }) {
            return NotificationAction::Skip;
        }
        let upgraded = self
            .last_fallback
            .remove(kind)
            .is_some_and(|prev| now.saturating_duration_since(prev) < Self::UPGRADE_WINDOW);
        self.last_any.insert(kind.to_owned(), now);
        self.last_rich
            .insert(kind.to_owned(), (title.to_owned(), body.to_owned(), now));
        if upgraded {
            NotificationAction::UpgradeFallback
        } else {
            NotificationAction::Show
        }
    }
}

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
    _composition: Option<DirectCompositionHost>,
    window: IslandWindow,
    last_tick: Instant,
    item: PopupItem,
    pressed: bool,
    enter_spring: Spring,
    y_spring: Spring,
    hold_elapsed: f32,
    exiting: bool,
    vanish_elapsed: f32,
    dirty: bool,
}

impl DesktopPopups {
    pub fn has_windows(&self) -> bool {
        !self.windows.is_empty()
    }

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
            let window = if renderer.is_layered() {
                IslandWindow::new_layered(rect.w, rect.h, "Wisland 通知", false)?
            } else {
                IslandWindow::new(rect.w, rect.h, "Wisland 通知")?
            };
            window.set_position(
                (rect.x * self.screen_dpi).round() as i32,
                (rect.y * self.screen_dpi).round() as i32,
            );
            let _ = window.set_exclude_from_capture(self.exclude_from_capture);
            let (surface, composition) = crate::secondary_surface(renderer, &window)?;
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
                pressed: false,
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

    pub fn upgrade_latest(
        &mut self,
        kind: &str,
        title: String,
        body: String,
        now: Instant,
    ) -> bool {
        let Some(popup) = self
            .windows
            .iter_mut()
            .find(|p| !p.exiting && p.item.kind == kind)
        else {
            return false;
        };
        popup.item.title = title;
        popup.item.body = body;
        popup.hold_elapsed = 0.0;
        popup.last_tick = now;
        popup.dirty = true;
        true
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
                        popup.pressed = false;
                        if popup.item.hovered {
                            popup.item.hovered = false;
                            if !popup.exiting {
                                popup.hold_elapsed = 0.0;
                            }
                            popup.dirty = true;
                        }
                    }
                    WinEvent::MouseDown {
                        button: MouseButton::Left,
                        ..
                    } => {
                        popup.pressed = !popup.exiting;
                    }
                    WinEvent::CancelPointer => popup.pressed = false,
                    WinEvent::MouseUp {
                        button: MouseButton::Left,
                        ..
                    } if popup.pressed => {
                        popup.window.hide();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_blocked_restore_does_not_block_ui_or_toggle_twice() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (release, wait) = mpsc::channel();
        let mut activations = Activations::default();
        let now = Instant::now();
        activations.request(&rt, &tx, "wechat", false, now, move || {
            wait.recv_timeout(Duration::from_secs(2)).is_ok()
        });
        activations.request(&rt, &tx, "wechat", true, now, || false);
        assert_eq!(activations.pending.len(), 1);
        assert!(rx.try_recv().is_err());
        release.send(()).unwrap();
        assert!(
            matches!(rx.blocking_recv(), Some(crate::AsyncMsg::ActivationDone(k, true)) if k=="wechat")
        );
        assert!(activations.finish("wechat", now));
        activations.request(&rt, &tx, "wechat", false, now, || false);
        assert!(activations.pending.is_empty());
        activations.request(
            &rt,
            &tx,
            "wechat",
            false,
            now + Duration::from_secs(1),
            || false,
        );
        assert!(matches!(
            rx.blocking_recv(),
            Some(crate::AsyncMsg::ActivationDone(_, false))
        ));
    }

    #[test]
    fn deduper_suppresses_cross_source_duplicates_and_upgrades_fallbacks() {
        let mut deduper = NotificationDeduper::default();
        let t0 = Instant::now();
        // Flash arrives first, then popup scanner fires 800ms later -> suppressed.
        assert_eq!(
            deduper.classify("feishu", true, "飞书", "新消息", t0),
            NotificationAction::Show
        );
        assert_eq!(
            deduper.classify("feishu", true, "飞书", "新消息", t0 + Duration::from_millis(800)),
            NotificationAction::Skip
        );
        // Real toast arrives 1.2s after flash -> upgrades existing fallback instead of doubling.
        assert_eq!(
            deduper.classify("feishu", false, "Alice", "Hi", t0 + Duration::from_millis(1200)),
            NotificationAction::UpgradeFallback
        );
        // Duplicate identical toast within 3s -> suppressed.
        assert_eq!(
            deduper.classify("feishu", false, "Alice", "Hi", t0 + Duration::from_millis(2000)),
            NotificationAction::Skip
        );
        // Distinct second message -> shown normally.
        assert_eq!(
            deduper.classify("feishu", false, "Alice", "Second", t0 + Duration::from_millis(2100)),
            NotificationAction::Show
        );
        // Trailing flash/popup after a real toast -> suppressed within 8s.
        assert_eq!(
            deduper.classify("feishu", true, "飞书", "新消息", t0 + Duration::from_millis(4000)),
            NotificationAction::Skip
        );
    }
}
