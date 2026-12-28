use crate::config_sync::{animation_period, body_bounds, save_tab_order, sync_knowledge_views};
use crate::frame_loop::AppState;
use crate::knowledge_capture::{CaptureRequest, Material};
use crate::workers::{AsyncMsg, MediaCommand, spawn_translation};
use std::time::{Duration, Instant};
use wisland_core::shape::{PointF, RectF};
use wisland_core::state::{IslandGeometry, IslandMode, NAV_H, PAD};
use wisland_core::theme::MotionMode;
use wisland_render::{
    CompactRenderState, CompactViewMode, ExpandedRenderState, HomeLayout, HomeTarget, PageKey,
    layout_expanded_hit_zones,
};
use wisland_win32::{
    IslandWindow, MouseButton, NotificationItem, WinEvent, exe_name_of_hwnd,
    is_shell_flash_candidate, launch_app, read_clipboard_files, read_clipboard_image,
    read_clipboard_text,
};

pub(crate) const HOTKEY_TOGGLE_ID: i32 = 1;
pub(crate) const HOTKEY_CLIPBOARD_ID: i32 = 2;
pub(crate) const HOTKEY_TRANSLATE_ID: i32 = 3;
pub(crate) const HOTKEY_KNOWLEDGE_ID: i32 = 4;

pub(crate) fn page_content_height(expanded: &ExpandedRenderState) -> f32 {
    if expanded.active_tab == PageKey::Clipboard && expanded.clipboard_cards.is_empty() {
        150.0
    } else {
        expanded.tab_preferred_height(expanded.active_tab)
    }
}
// Logical pixels at the DPI where the press began. Tab reordering needs more travel.
const ISLAND_DRAG_SLOP: f32 = 5.0;
const TAB_DRAG_SLOP: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PressTarget {
    Island,
    Compact,
    CompactPet,
    HomePet,
    Control,
}

impl PressTarget {
    fn expanded(control_hit: bool, home: Option<HomeTarget>) -> Self {
        if control_hit {
            Self::Control
        } else if home == Some(HomeTarget::Pet) {
            Self::HomePet
        } else {
            Self::Island
        }
    }

    fn compact(mini: bool, in_pet_zone: bool) -> Self {
        if mini {
            Self::Island
        } else if in_pet_zone {
            Self::CompactPet
        } else {
            Self::Compact
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlayTarget {
    Compact,
    Expanded,
}

pub(crate) struct PointerPress {
    pub(crate) at: Instant,
    pub(crate) screen: PointF,
    pub(crate) offset: PointF,
    pub(crate) dpi: f32,
    pub(crate) foreground: isize,
    pub(crate) play: Option<(PlayTarget, String, String)>,
    target: PressTarget,
}

impl PointerPress {
    fn compact_play(&self) -> bool {
        matches!(&self.play, Some((PlayTarget::Compact, _, _)))
    }
    fn moved(&self, screen: PointF) -> bool {
        (screen.x - self.screen.x).hypot(screen.y - self.screen.y) >= ISLAND_DRAG_SLOP * self.dpi
    }

    pub(crate) fn is_held(&self, button_down: bool, foreground: isize) -> bool {
        button_down && foreground == self.foreground
    }

    pub(crate) fn captures_pointer(&self) -> bool {
        self.target != PressTarget::Control
    }

    pub(crate) fn can_drag(&self) -> bool {
        matches!(self.target, PressTarget::Island | PressTarget::HomePet)
    }

    // Only feed positions from this gesture: a held move, a held poll or
    // the up message itself. Once crossed, returning to the origin is still a drag.
    fn begin_drag_if_moved(
        &self,
        geom: &mut IslandGeometry,
        screen: PointF,
        foreground: isize,
    ) -> bool {
        if geom.mode == IslandMode::Dragging
            || foreground != self.foreground
            || self.play.is_some()
            || !self.can_drag()
            || !self.moved(screen)
        {
            return false;
        }
        geom.begin_drag();
        true
    }

    fn is_click(&self, screen: PointF, foreground: isize) -> bool {
        foreground == self.foreground && !self.moved(screen)
    }

    fn play_command(
        self,
        release: Option<PlayTarget>,
        app: &str,
        title: &str,
    ) -> Option<(String, String)> {
        let (target, pressed_app, pressed_title) = self.play?;
        (release == Some(target)
            && !pressed_app.is_empty()
            && pressed_app == app
            && pressed_title == title)
            .then_some((pressed_app, pressed_title))
    }
}

#[cfg(test)]
mod pointer_tests;

pub(crate) fn update_compact_hover(
    compact: &mut CompactRenderState,
    local: &IslandGeometry,
    point: PointF,
    enter: &mut Option<Instant>,
    now: Instant,
) {
    let body = body_bounds(local);
    if compact.in_play_zone(body, local.edge, point) || compact.in_pet_zone(body, local.edge, point)
    {
        *enter = None;
    } else {
        enter.get_or_insert(now);
    }
}

pub(crate) fn play_target(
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
    compact
        .hit_play(body, local.edge, point)
        .then_some(PlayTarget::Compact)
}

fn seek_ratio(
    view: &ExpandedRenderState,
    body: RectF,
    track: RectF,
    pointer: PointF,
    pressed_generation: u64,
    current_generation: u64,
) -> Option<f64> {
    if pressed_generation != current_generation
        || !view.home.can_seek
        || view.active_tab != PageKey::Home
        || track.w <= 0.
    {
        return None;
    }
    // Map x through the page transition even when the cursor has left the page.
    let x = view
        .layout_point(body, PointF::new(pointer.x, track.center().y))
        .x;
    Some(f64::from(((x - track.x) / track.w).clamp(0., 1.)))
}

pub(crate) fn cycle_compact_view(current: CompactViewMode, forward: bool) -> CompactViewMode {
    const ORDER: [CompactViewMode; 4] = [
        CompactViewMode::Clock,
        CompactViewMode::Pet,
        CompactViewMode::Media,
        CompactViewMode::Monitor,
    ];
    let idx = ORDER.iter().position(|&m| m == current).unwrap_or(0);
    let next = if forward {
        (idx + 1) % ORDER.len()
    } else {
        (idx + ORDER.len() - 1) % ORDER.len()
    };
    ORDER[next]
}

pub(crate) fn on_tab_strip(tabs: &[RectF], point: PointF) -> bool {
    let (Some(first), Some(last)) = (tabs.first(), tabs.last()) else {
        return false;
    };
    (first.x..=last.x + last.w).contains(&point.x)
        && (first.y..=first.y + first.h).contains(&point.y)
}

pub(crate) fn wheel_steps(remainder: &mut f32, delta: f32) -> isize {
    if remainder.signum() != delta.signum() {
        *remainder = 0.0;
    }
    *remainder += delta;
    let steps = remainder.trunc();
    *remainder -= steps;
    steps as isize
}

pub(crate) fn wheel_index(count: usize, index: usize, steps: isize) -> Option<usize> {
    let next = index
        .saturating_add_signed(steps.saturating_neg())
        .min(count.checked_sub(1)?);
    (next != index).then_some(next)
}

pub(crate) fn wheel_tab(tabs: &[PageKey], current: PageKey, steps: isize) -> Option<PageKey> {
    let index = tabs.iter().position(|tab| *tab == current)?;
    Some(tabs[wheel_index(tabs.len(), index, steps)?])
}

pub(crate) struct TabDragState {
    pub(crate) key: PageKey,
    pub(crate) press_x: f32,
    pub(crate) offset_x: f32,
    pub(crate) active: bool,
    pub(crate) start_order: Vec<PageKey>,
}

fn should_schedule_hover_leave(
    expanded: bool,
    expand_mode: &str,
    editing_text: bool,
    inside_island: bool,
) -> bool {
    expanded && expand_mode == "hover" && !editing_text && !inside_island
}

impl AppState<'_> {
    fn schedule_hover_leave_if_outside(&mut self, logical: PointF, now: Instant) {
        let inside = self.placement.to_client(&self.geom).hit_test(logical);
        if should_schedule_hover_leave(
            self.geom.expanded,
            &self.isl_cfg.expand_mode,
            self.expanded.translate.editing || self.expanded.search_focus.is_some(),
            inside,
        ) {
            self.hover_leave_at = Some(now);
        }
    }

    pub(crate) fn try_begin_island_drag(&mut self, screen: PointF, foreground: isize) {
        if self
            .pointer_press
            .as_ref()
            .is_some_and(|press| press.begin_drag_if_moved(&mut self.geom, screen, foreground))
        {
            self.compact.pet_pressed = false;
            self.expanded.pointer_down = false;
            self.expanded.home.pressed = None;
            self.hover_enter_at = None;
            self.hover_leave_at = None;
            self.dirty = true;
        }
    }

    fn clear_passthrough(&mut self) -> bool {
        if !self.passthrough {
            return false;
        }
        self.passthrough = false;
        self.window.set_passthrough(false);
        self.expanded.home.passthrough = false;
        self.config
            .set("island.passthrough", serde_json::Value::Bool(false));
        let _ = self.config.save(&self.config_path);
        self.dirty = true;
        true
    }

    pub(crate) fn refresh_display_timing(&mut self) {
        self.display_hz = self.window.refresh_hz().clamp(24, 1000);
        self.interaction_period = animation_period(self.display_hz);
    }

    pub(crate) fn handle_window_events(&mut self, now: Instant) {
        for ev in self.window.pump_events() {
            match ev {
                WinEvent::Quit => self.running = false,
                WinEvent::Hotkey { id } => match id {
                    HOTKEY_TOGGLE_ID => {
                        self.hover_enter_at = None;
                        self.hover_leave_at = None;
                        let was_passthrough = self.clear_passthrough();
                        self.geom.set_expanded(
                            was_passthrough || !self.geom.expanded,
                            page_content_height(&self.expanded) * self.scale,
                        );
                        self.dirty = true;
                    }
                    HOTKEY_CLIPBOARD_ID => {
                        self.clear_passthrough();
                        self.expanded.active_tab = PageKey::Clipboard;
                        self.geom
                            .set_expanded(true, page_content_height(&self.expanded) * self.scale);
                        self.dirty = true;
                    }
                    HOTKEY_TRANSLATE_ID => {
                        self.clear_passthrough();
                        self.expanded.active_tab = PageKey::Translate;
                        self.geom
                            .set_expanded(true, page_content_height(&self.expanded) * self.scale);
                        if let Some(txt) = read_clipboard_text() {
                            spawn_translation(
                                &self.rt,
                                &self.config,
                                txt,
                                &mut self.expanded,
                                &self.tx,
                            );
                        }
                        self.dirty = true;
                    }
                    HOTKEY_KNOWLEDGE_ID => {
                        let mut materials: Vec<_> = read_clipboard_files()
                            .into_iter()
                            .map(Material::File)
                            .collect();
                        let max_bytes = self
                            .config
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
                            let _ = self.tx.send(AsyncMsg::Captured(
                                "剪贴板中没有可收集的文字、截图或文件".into(),
                                false,
                            ));
                        } else {
                            self.queue_capture(CaptureRequest::new(materials, &self.config));
                        }
                    }
                    _ => {}
                },
                WinEvent::TrayCommand { id } => self.handle_tray_command(id),
                WinEvent::FilesDropped(paths) => {
                    let materials = paths.into_iter().map(Material::File).collect();
                    self.queue_capture(CaptureRequest::new(materials, &self.config));
                }
                WinEvent::TextDropped(text) => {
                    self.queue_capture(CaptureRequest::new(
                        vec![Material::Text(text)],
                        &self.config,
                    ));
                }
                WinEvent::MouseWheel { delta, .. } if !self.geom.expanded && delta != 0.0 => {
                    let previous = self.compact.mode;
                    let selected = if matches!(
                        previous,
                        CompactViewMode::Clock
                            | CompactViewMode::Pet
                            | CompactViewMode::Media
                            | CompactViewMode::Monitor
                    ) {
                        previous
                    } else {
                        self.wheel_view.map_or(self.base_view, |(view, _)| view)
                    };
                    // Browse without changing the saved preference or the rotation base.
                    let temporary = cycle_compact_view(selected, delta < 0.0);
                    let seconds = self.compact_cycle.wheel_hold_seconds();
                    self.wheel_view = Some((temporary, now + Duration::from_secs(seconds)));
                    self.rotation_elapsed = Duration::ZERO;
                    if self.geom.motion_mode != MotionMode::Quiet {
                        self.compact.switch_from = Some(previous);
                        self.compact.switch_direction = delta.signum();
                        self.compact.switch_progress = 0.0;
                        self.compact_switch_at = Some(now);
                        if self.geom.edge.is_horizontal() {
                            self.geom.w.v += 110.0 * delta.signum();
                        } else {
                            self.geom.h.v += 85.0 * delta.signum();
                        }
                    }
                    self.dirty = true;
                }
                WinEvent::MouseWheel { delta, logical } if self.geom.expanded => {
                    let body = body_bounds(&self.placement.to_client(&self.geom));
                    let logical = self.expanded.layout_point(body, logical);
                    if self.expanded.active_tab == PageKey::Stocks {
                        let zones = layout_expanded_hit_zones(body, &self.expanded);
                        if let Some(layout) = zones.stocks_layout.as_ref()
                            && on_tab_strip(&layout.subtabs, logical)
                        {
                            self.wheel_remainder = 0.0;
                            self.market_wheel_remainder = 0.0;
                            let steps = wheel_steps(&mut self.stock_wheel_remainder, delta);
                            if let Some(next) = wheel_index(
                                layout.subtabs.len(),
                                self.expanded.m4.stock_subtab,
                                steps,
                            ) {
                                self.expanded.m4.stock_subtab = next;
                                self.dirty = true;
                            }
                            continue;
                        }
                        if let Some(tabs) = zones
                            .stocks_layout
                            .as_ref()
                            .and_then(|layout| layout.market_tabs.as_ref())
                            && on_tab_strip(tabs, logical)
                        {
                            self.wheel_remainder = 0.0;
                            self.stock_wheel_remainder = 0.0;
                            let steps = wheel_steps(&mut self.market_wheel_remainder, delta);
                            if let Some(next) =
                                wheel_index(tabs.len(), self.expanded.m4.stock_market, steps)
                            {
                                self.expanded.m4.select_market(next);
                                self.dirty = true;
                            }
                            continue;
                        }
                        if let Some(layout) = &zones.stocks_layout {
                            self.dirty |=
                                layout.scroll_watchlist(&mut self.expanded.m4, logical, delta);
                        }
                    }
                    if self.expanded.active_tab == PageKey::Knowledge {
                        let zones = layout_expanded_hit_zones(body, &self.expanded);
                        let rects: Vec<RectF> =
                            zones.knowledge_filters.iter().map(|(_, r)| *r).collect();
                        if on_tab_strip(&rects, logical) {
                            self.wheel_remainder = 0.0;
                            self.market_wheel_remainder = 0.0;
                            let steps = wheel_steps(&mut self.stock_wheel_remainder, delta);
                            let current = zones
                                .knowledge_filters
                                .iter()
                                .position(|(f, _)| *f == self.expanded.knowledge_filter)
                                .unwrap_or(0);
                            if let Some(next) =
                                wheel_index(zones.knowledge_filters.len(), current, steps)
                            {
                                self.expanded.knowledge_filter =
                                    zones.knowledge_filters[next].0.to_owned();
                                self.expanded.knowledge_offset = 0;
                                self.expanded.knowledge_scroll = 0.0;
                                if let Some(store) = &self.knowledge_store {
                                    sync_knowledge_views(store, &mut self.expanded);
                                }
                                self.dirty = true;
                            }
                            continue;
                        }
                    }
                    self.stock_wheel_remainder = 0.0;
                    self.market_wheel_remainder = 0.0;
                    if self.expanded.active_tab == PageKey::Home {
                        let zones = layout_expanded_hit_zones(body, &self.expanded);
                        if let Some(home) = zones.home
                            && HomeLayout::contains(home.launcher_strip, logical)
                        {
                            let max_scroll = home.max_scroll(self.expanded.home.launcher.len());
                            if max_scroll > 0.0 {
                                let next = (self.expanded.home.launcher_scroll - delta * 64.0)
                                    .clamp(0.0, max_scroll);
                                if (next - self.expanded.home.launcher_scroll).abs() > 0.1 {
                                    self.expanded.home.launcher_scroll = next;
                                    self.dirty = true;
                                }
                                continue;
                            }
                        }
                    }
                    if logical.y >= body.y && logical.y <= body.y + PAD - 2.0 + NAV_H + 8.0 {
                        let steps = wheel_steps(&mut self.wheel_remainder, delta);
                        if let Some(next) =
                            wheel_tab(&self.expanded.visible_tabs, self.expanded.active_tab, steps)
                        {
                            self.expanded.active_tab = next;
                            self.dirty = true;
                        }
                        continue;
                    }
                    if self.expanded.active_tab == PageKey::Translate {
                        let zones = layout_expanded_hit_zones(body, &self.expanded);
                        if zones.translate_result_max_scroll > 0.0 {
                            let next = (self.expanded.translate.result_scroll - delta * 40.0)
                                .clamp(0.0, zones.translate_result_max_scroll);
                            if (next - self.expanded.translate.result_scroll).abs() > 0.1 {
                                self.expanded.translate.result_scroll = next;
                                self.dirty = true;
                            }
                        }
                        continue;
                    }
                    if self.expanded.active_tab == PageKey::Clipboard {
                        let zones = layout_expanded_hit_zones(body, &self.expanded);
                        if zones.clipboard_max_scroll > 0.0 {
                            let next = (self
                                .expanded
                                .clipboard_scroll
                                .min(zones.clipboard_max_scroll)
                                - delta * 64.0)
                                .clamp(0.0, zones.clipboard_max_scroll);
                            if (next - self.expanded.clipboard_scroll).abs() > 0.1 {
                                self.expanded.clipboard_scroll = next;
                                self.dirty = true;
                            }
                        }
                        continue;
                    }
                    if self.expanded.active_tab == PageKey::Knowledge {
                        let zones = layout_expanded_hit_zones(body, &self.expanded);
                        if zones.knowledge_max_scroll > 0.0 {
                            let next = (self.expanded.knowledge_scroll - delta * 64.0)
                                .clamp(0.0, zones.knowledge_max_scroll);
                            if (next - self.expanded.knowledge_scroll).abs() > 0.1 {
                                self.expanded.knowledge_scroll = next;
                                self.dirty = true;
                            }
                        }
                        continue;
                    }
                    if let PageKey::Plugin(plugin_id) = self.expanded.active_tab {
                        self.handle_plugin_event(
                            plugin_id,
                            wisland_sdk::PluginEvent::Scroll { delta },
                            now,
                        );
                        continue;
                    }
                    continue;
                }
                WinEvent::MouseUp {
                    button: MouseButton::Right,
                    logical,
                    ..
                } => {
                    self.handle_right_click(logical, now);
                }
                WinEvent::MouseDown {
                    button: MouseButton::Left,
                    screen,
                    logical,
                } => {
                    let local = self.placement.to_client(&self.geom);
                    if self.geom.mode != IslandMode::Dragging && local.hit_test(logical) {
                        let logical = if self.geom.expanded {
                            let point = self.expanded.layout_point(body_bounds(&local), logical);
                            self.expanded.pointer_down = true;
                            self.expanded.hover_pos = Some(point);
                            self.dirty = true;
                            point
                        } else {
                            logical
                        };
                        let mut control_hit = false;
                        let mut home_pressed = None;
                        if self.geom.expanded {
                            let body = body_bounds(&local);
                            let zones = layout_expanded_hit_zones(body, &self.expanded);
                            home_pressed = zones
                                .home
                                .and_then(|home| home.hit(logical, &self.expanded.home));
                            control_hit = zones.hit_interactive(logical, &self.expanded);
                            if let Some(tab) = zones.hit_tab(logical) {
                                control_hit = true;
                                if let Some((_, tab_r)) = zones.tabs.iter().find(|(k, _)| *k == tab)
                                {
                                    self.expanded.active_tab = tab;
                                    self.tab_drag = Some(TabDragState {
                                        key: tab,
                                        press_x: screen.x,
                                        offset_x: logical.x - tab_r.x,
                                        active: false,
                                        start_order: self.expanded.visible_tabs.clone(),
                                    });
                                    self.dirty = true;
                                }
                            } else if zones.hit_onboarding_skip(logical) {
                                self.expanded.onboarding_step = None;
                                self.config
                                    .set("island.onboarding_done", serde_json::json!(true));
                                let _ = self.config.save(&self.config_path);
                                self.dirty = true;
                            } else if zones.hit_onboarding_next(logical) {
                                if let Some(step) = self.expanded.onboarding_step {
                                    if step + 1 < 3 {
                                        self.expanded.onboarding_step = Some(step + 1);
                                    } else {
                                        self.expanded.onboarding_step = None;
                                        self.config
                                            .set("island.onboarding_done", serde_json::json!(true));
                                        let _ = self.config.save(&self.config_path);
                                    }
                                    self.dirty = true;
                                }
                            } else if zones.hit_settings(logical) {
                                control_hit = true;
                            } else if let Some(track) = zones.media_timeline
                                && let Some(ratio) = zones.hit_media_timeline(logical)
                            {
                                self.active_slider =
                                    Some(crate::frame_loop::ActiveSlider::MediaSeek {
                                        track,
                                        generation: self.lyric_generation,
                                    });
                                self.expanded.home.seek_preview = Some(ratio);
                                self.window.set_mouse_capture();
                                control_hit = true;
                            } else if let PageKey::Plugin(plugin_id) = self.expanded.active_tab
                                && let Some((slider_id, ratio)) = zones.hit_plugin_slider(logical)
                                && let Some((_, track)) = zones
                                    .plugin_sliders
                                    .iter()
                                    .rev()
                                    .find(|(id, _)| id == slider_id)
                            {
                                let slider_id = slider_id.to_owned();
                                self.active_slider =
                                    Some(crate::frame_loop::ActiveSlider::Plugin {
                                        plugin_id,
                                        slider_id: slider_id.clone(),
                                        track: *track,
                                    });
                                self.window.set_mouse_capture();
                                self.handle_plugin_event(
                                    plugin_id,
                                    wisland_sdk::PluginEvent::SliderChange {
                                        id: slider_id,
                                        value: ratio,
                                    },
                                    now,
                                );
                            } else if self.expanded.active_tab == PageKey::Controls
                                && let Some(ctrl) = zones.controls
                            {
                                let in_rect = |r: RectF| {
                                    logical.x >= r.x
                                        && logical.x <= r.x + r.w
                                        && logical.y >= r.y
                                        && logical.y <= r.y + r.h
                                };
                                if in_rect(ctrl.vol_slider)
                                    && !in_rect(ctrl.vol_icon)
                                    && ctrl.vol_slider.w > 1.0
                                {
                                    let ratio = wisland_render::ControlsLayout::slider_ratio(
                                        ctrl.vol_slider,
                                        logical.x,
                                    );
                                    self.active_slider = Some(
                                        crate::frame_loop::ActiveSlider::Volume(ctrl.vol_slider),
                                    );
                                    self.window.set_mouse_capture();
                                    self.handle_control_action(
                                        wisland_render::ControlAction::Volume(ratio),
                                    );
                                } else if in_rect(ctrl.bri_slider)
                                    && ctrl.bri_slider.w > 1.0
                                    && self.expanded.m4.brightness_pct.is_some()
                                {
                                    let ratio = wisland_render::ControlsLayout::slider_ratio(
                                        ctrl.bri_slider,
                                        logical.x,
                                    );
                                    self.active_slider =
                                        Some(crate::frame_loop::ActiveSlider::Brightness(
                                            ctrl.bri_slider,
                                        ));
                                    self.window.set_mouse_capture();
                                    self.handle_control_action(
                                        wisland_render::ControlAction::Brightness(ratio),
                                    );
                                }
                            }
                        }
                        let target = if self.geom.expanded {
                            PressTarget::expanded(
                                control_hit || self.active_slider.is_some(),
                                home_pressed,
                            )
                        } else {
                            let mini = self.minimized_for_maximize && !self.show_normal_compact;
                            let in_pet_zone = !mini
                                && self.compact.in_pet_zone(
                                    body_bounds(&local),
                                    local.edge,
                                    logical,
                                );
                            PressTarget::compact(mini, in_pet_zone)
                        };
                        let press = PointerPress {
                            at: now,
                            screen,
                            offset: PointF::new(
                                self.geom.cx.x - screen.x / self.placement.dpi,
                                self.geom.cy.x - screen.y / self.placement.dpi,
                            ),
                            dpi: self.placement.dpi,
                            foreground: IslandWindow::foreground_window(),
                            play: if self.minimized_for_maximize
                                && !self.show_normal_compact
                                && !self.geom.expanded
                            {
                                None
                            } else {
                                play_target(&local, &self.expanded, &self.compact, logical).map(
                                    |target| {
                                        (
                                            target,
                                            self.media_app_id.clone(),
                                            self.compact.media_title.clone(),
                                        )
                                    },
                                )
                            },
                            target,
                        };
                        // The contour can retract from under a stationary press.
                        // Keep receiving the release until this gesture ends.
                        if press.captures_pointer() {
                            self.window.set_mouse_capture();
                        }
                        if press.compact_play() {
                            self.compact.play_pressed = true;
                            self.dirty = true;
                        }
                        self.pointer_press = Some(press);
                        let compact_pet = target == PressTarget::CompactPet;
                        if compact_pet != self.compact.pet_pressed {
                            self.compact.pet_pressed = compact_pet;
                            self.dirty = true;
                        }
                        self.hover_enter_at = None;
                        self.hover_leave_at = None;
                        if home_pressed != self.expanded.home.pressed {
                            self.expanded.home.pressed = home_pressed;
                            self.dirty = true;
                        }
                    }
                }
                WinEvent::MouseMove {
                    logical,
                    screen,
                    left_down,
                } => {
                    self.hover_leave_at = None;
                    if self.active_slider.is_some() {
                        if !left_down {
                            self.active_slider = None;
                            self.dirty |= self.expanded.home.seek_preview.take().is_some();
                            self.expanded.home.pressed = None;
                            self.expanded.pointer_down = false;
                            self.pointer_press = None;
                            self.window.release_mouse_capture();
                            self.schedule_hover_leave_if_outside(logical, now);
                        } else if let Some(slider) = self.active_slider.as_ref() {
                            match slider {
                                crate::frame_loop::ActiveSlider::MediaSeek {
                                    track,
                                    generation,
                                } => {
                                    let body = body_bounds(&self.placement.to_client(&self.geom));
                                    self.expanded.home.seek_preview = seek_ratio(
                                        &self.expanded,
                                        body,
                                        *track,
                                        logical,
                                        *generation,
                                        self.lyric_generation,
                                    );
                                    self.dirty = true;
                                }
                                crate::frame_loop::ActiveSlider::Volume(track) if track.w > 1.0 => {
                                    let ratio = wisland_render::ControlsLayout::slider_ratio(
                                        *track, logical.x,
                                    );
                                    self.handle_control_action(
                                        wisland_render::ControlAction::Volume(ratio),
                                    );
                                }
                                crate::frame_loop::ActiveSlider::Brightness(track)
                                    if track.w > 1.0 =>
                                {
                                    let ratio = wisland_render::ControlsLayout::slider_ratio(
                                        *track, logical.x,
                                    );
                                    self.handle_control_action(
                                        wisland_render::ControlAction::Brightness(ratio),
                                    );
                                }
                                crate::frame_loop::ActiveSlider::Plugin {
                                    plugin_id,
                                    slider_id,
                                    track,
                                } if track.w > 1.0 => {
                                    let pid = *plugin_id;
                                    let sid = slider_id.clone();
                                    let body = body_bounds(&self.placement.to_client(&self.geom));
                                    let point = self.expanded.layout_point(body, logical);
                                    let ratio =
                                        wisland_render::ExpandedHitZones::plugin_slider_ratio(
                                            *track, point.x,
                                        );
                                    self.handle_plugin_event(
                                        pid,
                                        wisland_sdk::PluginEvent::SliderChange {
                                            id: sid,
                                            value: ratio,
                                        },
                                        now,
                                    );
                                }
                                _ => {}
                            }
                            continue;
                        }
                    }
                    if let Some(drag) = self.tab_drag.as_mut() {
                        if !left_down {
                            let was_active = drag.active;
                            if was_active {
                                self.window.release_mouse_capture();
                                self.expanded.drag_tab = None;
                                self.expanded.drag_tab_lift = 0.0;
                                if self.expanded.visible_tabs != drag.start_order {
                                    save_tab_order(
                                        &mut self.config,
                                        &self.config_path,
                                        &self.expanded.visible_tabs,
                                    );
                                }
                                self.dirty = true;
                            }
                            self.tab_drag = None;
                            if was_active {
                                self.schedule_hover_leave_if_outside(logical, now);
                            }
                        } else if self.geom.expanded && self.expanded.visible_tabs.len() > 1 {
                            if !drag.active
                                && (screen.x - drag.press_x).abs()
                                    >= TAB_DRAG_SLOP * self.placement.dpi
                            {
                                drag.active = true;
                                self.window.set_mouse_capture();
                            }
                            if drag.active {
                                let zones = layout_expanded_hit_zones(
                                    body_bounds(&self.placement.to_client(&self.geom)),
                                    &self.expanded,
                                );
                                if let Some(idx) = self
                                    .expanded
                                    .visible_tabs
                                    .iter()
                                    .position(|&k| k == drag.key)
                                    && let Some((_, cur_r)) = zones.tabs.get(idx)
                                    && let (Some((_, first_r)), Some((_, last_r))) =
                                        (zones.tabs.first(), zones.tabs.last())
                                {
                                    let lo = first_r.x - 6.0;
                                    let hi = (last_r.x + last_r.w - cur_r.w + 6.0).max(lo);
                                    let drag_x = (logical.x - drag.offset_x).clamp(lo, hi);
                                    let cx = drag_x + cur_r.w * 0.5;
                                    if idx > 0 && cx < zones.tabs[idx - 1].1.center().x {
                                        self.expanded.visible_tabs.swap(idx, idx - 1);
                                    } else if idx + 1 < zones.tabs.len()
                                        && cx > zones.tabs[idx + 1].1.center().x
                                    {
                                        self.expanded.visible_tabs.swap(idx, idx + 1);
                                    }
                                    self.expanded.drag_tab = Some(drag.key);
                                    self.expanded.drag_tab_x = drag_x;
                                    self.expanded.drag_tab_lift = 1.0;
                                    self.dirty = true;
                                }
                                continue;
                            }
                        }
                    }
                    // The queue can contain a complete gesture before the next frame poll.
                    if left_down
                        && self.pointer_press.is_some()
                        && self.geom.mode != IslandMode::Dragging
                    {
                        self.try_begin_island_drag(screen, IslandWindow::foreground_window());
                    }
                    if !left_down
                        && self.geom.mode != IslandMode::Dragging
                        && !self.compact.play_pressed
                    {
                        if self
                            .pointer_press
                            .take()
                            .is_some_and(|p| p.captures_pointer())
                        {
                            self.window.release_mouse_capture();
                            self.schedule_hover_leave_if_outside(logical, now);
                        }
                        if std::mem::take(&mut self.compact.pet_pressed) {
                            self.dirty = true;
                        }
                        if self.expanded.home.pressed.take().is_some() {
                            self.dirty = true;
                        }
                    }
                    if self.pointer_press.is_none() && self.geom.expanded {
                        let body = body_bounds(&self.placement.to_client(&self.geom));
                        let logical = self.expanded.layout_point(body, logical);
                        let zones = layout_expanded_hit_zones(body, &self.expanded);
                        let home_hover = zones
                            .home
                            .and_then(|home| home.hit(logical, &self.expanded.home));
                        if home_hover != self.expanded.home.hover {
                            self.expanded.home.hover = home_hover;
                            self.dirty = true;
                        }
                        let over_media = zones
                            .home
                            .is_some_and(|home| HomeLayout::contains(home.media, logical));
                        self.cover_hover
                            .to(if over_media { 1.0 } else { 0.0 }, None, None);
                        let weather_hover = zones.hit_weather(logical);
                        if weather_hover != self.expanded.m4.weather_hover {
                            self.expanded.m4.weather_hover = weather_hover;
                            self.dirty = true;
                        }
                        let clip_hover = zones.hit_clipboard_target(logical);
                        if clip_hover != self.expanded.clipboard_hover {
                            self.expanded.clipboard_hover = clip_hover;
                            self.dirty = true;
                        }
                        let hover = zones.hit_tab(logical);
                        if hover != self.expanded.hover_tab {
                            self.expanded.hover_tab = hover;
                            self.dirty = true;
                        }
                        // Movement inside a single button does not change its
                        // appearance. Invalidate only on a target boundary.
                        if self.expanded.hover_pos != Some(logical)
                            || self.expanded.pointer_down != left_down
                        {
                            let hovered = |p: PointF| {
                                (
                                    (
                                        zones.hit_settings(p),
                                        zones.hit_onboarding_skip(p),
                                        zones.hit_onboarding_next(p),
                                        zones.hit_search(p),
                                        zones.hit_search_clear(p),
                                        zones.hit_message(p),
                                        zones.hit_message_action(p),
                                        zones.hit_knowledge_filter(p),
                                        zones.hit_knowledge_card(p),
                                        (
                                            zones.hit_translate_src_lang(p),
                                            zones.hit_translate_swap(p),
                                            zones.hit_translate_dst_lang(p),
                                            zones.hit_translate_engine(p),
                                            zones.hit_translate_submit(p),
                                            zones.hit_translate_source(p),
                                            zones.hit_translate_clipboard(p),
                                            zones.hit_translate_copy(p),
                                        ),
                                    ),
                                    (
                                        zones.hit_stocks(p),
                                        zones.hit_stock_subtab(p),
                                        zones.hit_stock_action(p),
                                        zones.hit_stock_research_report(p),
                                        zones.hit_control(p, &self.expanded.m4),
                                        zones.hit_volume_ratio(p).is_some(),
                                        zones.hit_clash_mode(p),
                                        zones.hit_media_prev(p),
                                        zones.hit_media_play(p),
                                        zones.hit_media_next(p),
                                        zones.hit_media_timeline(p).is_some(),
                                        (
                                            zones.hit_plugin_button(p),
                                            zones.hit_plugin_slider(p).is_some(),
                                        ),
                                    ),
                                )
                            };
                            self.dirty |= self.expanded.pointer_down != left_down
                                || self
                                    .expanded
                                    .hover_pos
                                    .is_none_or(|old| hovered(old) != hovered(logical));
                            self.expanded.hover_pos = Some(logical);
                            self.expanded.pointer_down = left_down;
                        }
                    } else if !left_down
                        && self.pointer_press.is_none()
                        && self.hover_expand
                        && !self.minimized_for_maximize
                        && self.isl_cfg.expand_mode == "hover"
                        && self.geom.mode == IslandMode::Anchored
                        && self
                            .geom
                            .hit_test(self.placement.client_to_display(logical))
                    {
                        let local = self.placement.to_client(&self.geom);
                        update_compact_hover(
                            &mut self.compact,
                            &local,
                            logical,
                            &mut self.hover_enter_at,
                            now,
                        );
                    }
                }
                WinEvent::MouseUp {
                    button: MouseButton::Left,
                    logical,
                    screen,
                } => {
                    if std::mem::take(&mut self.expanded.pointer_down) {
                        self.dirty = true;
                    }
                    if let Some(slider) = self.active_slider.take() {
                        self.pointer_press = None;
                        self.window.release_mouse_capture();
                        let local = self.placement.to_client(&self.geom);
                        if let crate::frame_loop::ActiveSlider::MediaSeek { track, generation } =
                            slider
                        {
                            self.expanded.home.seek_preview = None;
                            self.expanded.home.pressed = None;
                            self.expanded.home.hover = None;
                            self.dirty = true;
                            let body = body_bounds(&local);
                            if self.geom.expanded
                                && !self.fs_hidden
                                && let Some(ratio) = seek_ratio(
                                    &self.expanded,
                                    body,
                                    track,
                                    logical,
                                    generation,
                                    self.lyric_generation,
                                )
                            {
                                self.media_timeline.optimistic_seek(ratio, now);
                                self.expanded.home.position =
                                    self.media_timeline.current_position(now);
                                let _ = self.media_tx.send(MediaCommand::Seek {
                                    app: self.media_app_id.clone(),
                                    title: self.compact.media_title.clone(),
                                    ratio,
                                });
                            }
                        }
                        self.schedule_hover_leave_if_outside(logical, now);
                        continue;
                    }
                    if let Some(drag) = self.tab_drag.take() {
                        if !drag.active
                            && self.pointer_press.as_ref().is_some_and(|p| {
                                p.is_click(screen, IslandWindow::foreground_window())
                            })
                        {
                            self.sounds.click(&self.config);
                        }
                        // The pressed tab has already been selected. During its spring,
                        // a different tab can move beneath the same screen coordinate.
                        self.pointer_press = None;
                        if drag.active {
                            self.window.release_mouse_capture();
                            self.schedule_hover_leave_if_outside(logical, now);
                            self.expanded.drag_tab = None;
                            self.expanded.drag_tab_lift = 0.0;
                            if self.expanded.visible_tabs != drag.start_order {
                                save_tab_order(
                                    &mut self.config,
                                    &self.config_path,
                                    &self.expanded.visible_tabs,
                                );
                            }
                            self.dirty = true;
                        }
                        continue;
                    }
                    // Windows may coalesce every intermediate move. Use the release
                    // coordinate, never the live cursor after release.
                    let foreground = IslandWindow::foreground_window();
                    self.try_begin_island_drag(screen, foreground);
                    let Some(press) = self.pointer_press.take() else {
                        continue;
                    };
                    let captured = press.captures_pointer();
                    if captured {
                        self.window.release_mouse_capture();
                    }
                    if self.compact.play_pressed {
                        self.compact.play_pressed = false;
                        self.dirty = true;
                    }
                    if std::mem::take(&mut self.compact.pet_pressed) {
                        self.dirty = true;
                    }
                    if self.expanded.home.pressed.take().is_some() {
                        self.dirty = true;
                    }
                    if self.geom.mode == IslandMode::Dragging {
                        self.placement.drag_to(&mut self.geom, screen, press.offset);
                        self.placement.finish_drag(
                            &mut self.geom,
                            &mut self.config,
                            &self.config_path,
                        );
                        if captured {
                            self.schedule_hover_leave_if_outside(logical, now);
                        }
                        self.dirty = true;
                        continue;
                    }
                    let mut local = self.placement.to_client(&self.geom);
                    // A click that began on the rim still counts if the animated
                    // rim pulled back while the button was held.
                    if !self.geom.expanded && !local.hit_test(logical) {
                        local.poke.snap(0.);
                    }
                    if (!press.compact_play()
                        && press.can_drag()
                        && !press.is_click(screen, foreground))
                        || press.foreground != foreground
                        || !local.hit_test(logical)
                    {
                        if captured {
                            self.schedule_hover_leave_if_outside(logical, now);
                        }
                        continue;
                    }
                    let logical = if self.geom.expanded {
                        self.expanded.layout_point(body_bounds(&local), logical)
                    } else {
                        logical
                    };
                    // Let plugins control their own click feedback. Sliders and drags already returned.
                    if press.is_click(screen, foreground)
                        && (!self.geom.expanded
                            || !matches!(self.expanded.active_tab, PageKey::Plugin(_))
                            || layout_expanded_hit_zones(body_bounds(&local), &self.expanded)
                                .hit_settings(logical))
                    {
                        self.sounds.click(&self.config);
                    }
                    let release = if self.minimized_for_maximize
                        && !self.show_normal_compact
                        && !self.geom.expanded
                    {
                        None
                    } else {
                        play_target(&local, &self.expanded, &self.compact, logical)
                    };
                    if press.play.is_some() {
                        if let Some((app, title)) = press.play_command(
                            release,
                            &self.media_app_id,
                            &self.compact.media_title,
                        ) {
                            self.request_playback(app, title, now);
                        }
                        continue;
                    }
                    if release.is_none() {
                        if self.geom.expanded {
                            let bb = body_bounds(&local);
                            let zones = layout_expanded_hit_zones(bb, &self.expanded);
                            let over_pet = zones
                                .home
                                .and_then(|home| home.hit(logical, &self.expanded.home))
                                == Some(HomeTarget::Pet);
                            if (press.target == PressTarget::HomePet) == over_pet {
                                self.handle_expanded_click(&zones, logical, now);
                            }
                        } else if press.target == PressTarget::CompactPet {
                            if self
                                .compact
                                .in_pet_zone(body_bounds(&local), local.edge, logical)
                            {
                                self.pet.tap(now);
                                self.rotation_elapsed = Duration::ZERO;
                                self.dirty = true;
                            }
                        } else if self.compact.mode == CompactViewMode::Activity
                            && self.pending_update.is_some()
                            && !self.update_installing
                            && self.activity_open_path.is_none()
                        {
                            self.start_pending_update(now);
                        } else if self.compact.mode == CompactViewMode::Activity
                            && let Some(path) = self.activity_open_path.take()
                        {
                            let _ = launch_app(&path.to_string_lossy());
                            self.activity_until = None;
                            self.dirty = true;
                        } else if self.minimized_for_maximize && !self.show_normal_compact {
                            self.show_normal_compact = true;
                            self.dirty = true;
                        } else if self.isl_cfg.expand_mode != "never"
                            && !self
                                .compact
                                .in_play_zone(body_bounds(&local), local.edge, logical)
                            && !self
                                .compact
                                .in_pet_zone(body_bounds(&local), local.edge, logical)
                        {
                            self.geom.set_expanded(
                                true,
                                page_content_height(&self.expanded) * self.scale,
                            );
                            self.dirty = true;
                        }
                    }
                }
                WinEvent::CancelPointer => {
                    self.dirty |= self.expanded.home.seek_preview.take().is_some();
                    self.dirty |= std::mem::take(&mut self.expanded.pointer_down);
                    if self.active_slider.take().is_some() {
                        self.window.release_mouse_capture();
                    }
                    if let Some(drag) = self.tab_drag.take()
                        && drag.active
                    {
                        self.window.release_mouse_capture();
                        self.expanded.drag_tab = None;
                        self.expanded.drag_tab_lift = 0.0;
                        if self.expanded.visible_tabs != drag.start_order {
                            save_tab_order(
                                &mut self.config,
                                &self.config_path,
                                &self.expanded.visible_tabs,
                            );
                        }
                        self.dirty = true;
                    }
                    self.dirty |= std::mem::take(&mut self.compact.play_pressed);
                    self.dirty |= std::mem::take(&mut self.compact.pet_pressed);
                    self.pointer_press = None;
                    self.hover_enter_at = None;
                    if self.expanded.home.pressed.take().is_some() {
                        self.dirty = true;
                    }
                    if self.geom.mode == IslandMode::Dragging {
                        self.placement.finish_drag(
                            &mut self.geom,
                            &mut self.config,
                            &self.config_path,
                        );
                        self.dirty = true;
                    }
                }
                WinEvent::MouseLeave => {
                    self.dirty |= std::mem::take(&mut self.compact.play_hover);
                    self.dirty |= std::mem::take(&mut self.compact.pet_pressed);
                    self.dirty |= self.expanded.hover_tab.take().is_some();
                    self.dirty |= self.expanded.hover_pos.take().is_some();
                    self.dirty |= std::mem::take(&mut self.expanded.pointer_down);
                    self.dirty |= self.expanded.m4.weather_hover.take().is_some();
                    self.dirty |= self.expanded.clipboard_hover.take().is_some();
                    self.dirty |= self.expanded.home.hover.take().is_some();
                    self.dirty |= self.expanded.home.pressed.take().is_some();
                    self.cover_hover.to(0.0, None, None);
                    self.hover_enter_at = None;
                    if (self.geom.expanded
                        || (self.minimized_for_maximize && self.show_normal_compact))
                        && self.geom.mode != IslandMode::Dragging
                        && !self.expanded.translate.editing
                        && self.expanded.search_focus.is_none()
                        && self.isl_cfg.expand_mode == "hover"
                    {
                        self.hover_leave_at = Some(now);
                    }
                }
                WinEvent::ClockChanged => self.service_events.invalidate(now),
                WinEvent::DisplayChanged => {
                    self.service_events.invalidate(now);
                    self.refresh_display_timing();
                    if let Some(surface) = &mut self.composition {
                        surface.adapter.schedule(now);
                    }
                    self.backdrop_needs_refresh = true;
                    self.dirty = true;
                }
                WinEvent::DpiChanged { scale: new_dpi } => {
                    self.service_events.invalidate(now);
                    if self.geom.mode == IslandMode::Anchored {
                        self.placement.dpi = new_dpi;
                    }
                    self.backdrop_needs_refresh = true;
                    self.refresh_display_timing();
                    if self.renderer.is_layered() {
                        let (pw, ph) = self.window.physical_size();
                        self.renderer.resize(pw, ph, new_dpi);
                    }
                    self.dirty = true;
                }
                WinEvent::ShellFlash { hwnd } => {
                    if !is_shell_flash_candidate(hwnd) {
                        continue;
                    }
                    let exe = exe_name_of_hwnd(hwnd);
                    if let Some(app) = self.flash_processes.get(&exe) {
                        let deduped = self
                            .last_flash_by_kind
                            .get(&app.kind)
                            .is_some_and(|prev| now.duration_since(*prev) < Duration::from_secs(8));
                        if !deduped {
                            self.last_flash_by_kind.insert(app.kind.clone(), now);
                            let ts = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs_f64();
                            let _ = self.tx.send(AsyncMsg::Notifications(vec![NotificationItem {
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
                WinEvent::PowerChanged => {
                    if self
                        .config
                        .get_bool("system.hardware_capsules")
                        .unwrap_or(true)
                        && let Some(power) = wisland_win32::query_power_status()
                    {
                        let prev = self.last_power;
                        self.last_power = Some(power);
                        let pct = power.percent;
                        let sub = pct.map_or_else(String::new, |v| format!("{v}%"));
                        let progress = pct.map(|v| v as f32 / 100.0);
                        let ac_changed = prev.is_some_and(|p| p.ac_online != power.ac_online);
                        if power.ac_online || pct.is_some_and(|v| v > 25) {
                            self.low_battery_notified = false;
                        }
                        if ac_changed {
                            let (title, accent, dur_ms) = if power.ac_online {
                                let label = if pct == Some(100) {
                                    "已充满"
                                } else {
                                    "正在充电"
                                };
                                let green = wisland_core::theme::Rgba::rgb(0x30d158);
                                self.trigger_breath(green, Duration::from_millis(2400), now);
                                (label, green, 3200)
                            } else {
                                let col = if pct.is_some_and(|v| v <= 20) {
                                    wisland_core::theme::Rgba::rgb(0xff9f0a)
                                } else {
                                    self.theme.palette().on
                                };
                                ("使用电池", col, 2600)
                            };
                            self.compact.activity = Some(wisland_render::ActivityBanner {
                                glyph: wisland_core::theme::Glyphs::BOLT,
                                title: title.into(),
                                sub,
                                accent: Some(accent),
                                progress,
                            });
                            self.activity_until = Some(now + Duration::from_millis(dur_ms));
                            self.dirty = true;
                        } else if !power.ac_online
                            && pct.is_some_and(|v| v <= 20)
                            && !self.low_battery_notified
                        {
                            self.low_battery_notified = true;
                            let warn_col = wisland_core::theme::Rgba::rgb(0xff453a);
                            self.trigger_breath(warn_col, Duration::from_millis(3200), now);
                            self.compact.activity = Some(wisland_render::ActivityBanner {
                                glyph: wisland_core::theme::Glyphs::BOLT,
                                title: "电量偏低".into(),
                                sub,
                                accent: Some(warn_col),
                                progress,
                            });
                            self.activity_until = Some(now + Duration::from_millis(4500));
                            self.dirty = true;
                        }
                    }
                }
                WinEvent::DeviceChanged { arrived, bluetooth } => {
                    let debounced = self
                        .last_device_event
                        .is_some_and(|prev| now.duration_since(prev) < Duration::from_millis(1800));
                    if !debounced
                        && self
                            .config
                            .get_bool("system.hardware_capsules")
                            .unwrap_or(true)
                    {
                        self.last_device_event = Some(now);
                        let kind = if bluetooth {
                            "蓝牙设备"
                        } else {
                            "USB 外设"
                        };
                        self.compact.activity = Some(wisland_render::ActivityBanner {
                            glyph: if bluetooth {
                                wisland_core::theme::Glyphs::BT
                            } else {
                                wisland_core::theme::Glyphs::OPEN
                            },
                            title: format!("{kind}{}", if arrived { "已连接" } else { "已断开" }),
                            sub: String::new(),
                            accent: Some(if arrived {
                                wisland_core::theme::Rgba::rgb(0x30d158)
                            } else {
                                self.theme.palette().on
                            }),
                            progress: None,
                        });
                        self.activity_until = Some(now + Duration::from_millis(2400));
                        self.dirty = true;
                    }
                }
                WinEvent::Wake => {
                    if self.fs_hidden {
                        self.window.show();
                        self.fs_hidden = false;
                    }
                    self.show_normal_compact = true;
                    self.clear_passthrough();
                    self.hover_enter_at = None;
                    self.hover_leave_at = None;
                    self.geom
                        .set_expanded(true, page_content_height(&self.expanded) * self.scale);
                    self.dirty = true;
                }
                WinEvent::ImePreedit(preedit)
                    if self.expanded.search_focus == Some(self.expanded.active_tab) =>
                {
                    if !preedit.is_empty() && self.expanded.search_select_all {
                        self.expanded.search_query_mut().clear();
                        self.refresh_search();
                        self.expanded.search_select_all = false;
                    }
                    self.expanded.search_ime_preedit = preedit;
                    self.dirty = true;
                }
                WinEvent::ImePreedit(preedit) if self.expanded.translate.editing => {
                    if !preedit.is_empty() && self.expanded.translate.select_all {
                        self.expanded.translate.source_text.clear();
                        self.expanded.translate.select_all = false;
                    }
                    self.expanded.translate.ime_preedit = preedit;
                    self.dirty = true;
                }
                WinEvent::TextInput(unit)
                    if self.expanded.search_focus == Some(self.expanded.active_tab) =>
                {
                    self.handle_search_char(unit);
                }
                WinEvent::Escape
                    if self.expanded.search_focus == Some(self.expanded.active_tab) =>
                {
                    self.expanded.end_search_edit();
                    self.window.set_text_focus(false);
                    self.dirty = true;
                }
                WinEvent::TextInput(unit) if self.expanded.translate.editing => {
                    self.handle_translate_char(unit);
                }
                WinEvent::Escape if self.expanded.translate.editing => {
                    self.expanded.translate.editing = false;
                    self.expanded.translate.select_all = false;
                    self.expanded.translate.ime_preedit.clear();
                    self.window.set_text_focus(false);
                    self.dirty = true;
                }
                _ => {}
            }
        }
    }
}
