use std::path::Path;

use wisland_core::{
    config::Config,
    shape::{PointF, RectF},
    theme::Palette,
};
use wisland_render::{
    LiquidGlassRenderer, SETTINGS_CATEGORIES, SettingsViewState, layout_settings_hit_zones,
    settings_view::{SETTINGS_H, SETTINGS_SIDE_W, SETTINGS_W, SettingControl},
};
use wisland_win32::{DirectCompositionHost, IslandWindow, MouseButton, WinEvent};

use crate::settings_input::{self, Draft};

pub enum PanelAction {
    Close,
    SaveAndClose,
    Save,
    CheckConnection,
    CheckUpdate,
    InstallPlugin,
    UninstallPlugin,
    ReloadPlugins,
}

pub struct SettingsPanel {
    surface: LiquidGlassRenderer,
    _composition: Option<DirectCompositionHost>,
    window: IslandWindow,
    pub draft: Draft,
    view: SettingsViewState,
    dirty: bool,
    backdrop_dark: Option<bool>,
    pressed: Option<PointF>,
    select_all: bool,
}

impl SettingsPanel {
    pub fn open(
        renderer: &LiquidGlassRenderer,
        config: &Config,
        work: RectF,
        dpi: f32,
        category: usize,
        plugins: Vec<wisland_sdk::PluginMeta>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let w = SETTINGS_W.min(work.w);
        let h = SETTINGS_H.min(work.h);
        let window = if renderer.is_layered() {
            IslandWindow::new_layered(w, h, "Wisland 设置", true)?
        } else {
            IslandWindow::new_panel(w, h, "Wisland 设置")?
        };
        let (x, y) = (work.x + (work.w - w) / 2.0, work.y + (work.h - h) / 2.0);
        window.set_position((x * dpi).round() as i32, (y * dpi).round() as i32);
        let (mut surface, composition) = crate::secondary_surface(renderer, &window)?;
        // Decorative island fonts must not obscure the controls used to change them.
        if config
            .get_str("island.font_family")
            .is_some_and(|name| !name.is_empty())
        {
            surface.set_font_family("")?;
        }
        let draft = Draft::new(config);
        let mut view = SettingsViewState {
            category_idx: category,
            gpu_label: renderer.adapter_name().into(),
            custom_build: Path::new("CUSTOM_BUILD").is_file(),
            plugins,
            ..Default::default()
        };
        settings_input::sync(Some(&draft), config, &mut view);
        window.raise_panel();
        Ok(Self {
            surface,
            _composition: composition,
            window,
            draft,
            view,
            dirty: true,
            backdrop_dark: None,
            pressed: None,
            select_all: false,
        })
    }

    pub fn raise(&mut self, category: Option<usize>, config: &Config) {
        self.window.raise_panel();
        if let Some(category) = category {
            if !self.finish_edit(config) {
                return;
            }
            self.select_category(category);
            self.view.search.clear();
            self.sync(config);
        }
    }

    pub fn status(&mut self, message: String) {
        self.view.status = message;
        self.dirty = true;
    }

    pub fn hwnd(&self) -> isize {
        self.window.hwnd()
    }

    pub fn choose_menu(&self, items: &[wisland_win32::TrayMenuItem]) -> Option<u16> {
        self.window.choose_menu(items)
    }

    pub fn set_plugins(&mut self, plugins: Vec<wisland_sdk::PluginMeta>, config: &Config) {
        self.view.plugins = plugins;
        self.sync(config);
        self.dirty = true;
    }

    pub fn set_update_label(&mut self, label: Option<String>, config: &Config) {
        self.view.update_action_label = label;
        self.sync(config);
        self.dirty = true;
    }

    pub fn saved(&mut self, config: &Config) {
        self.draft = Draft::new(config);
        self.status("已自动保存".into());
        self.sync(config);
    }

    pub fn category(&self) -> usize {
        self.view.category_idx
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub fn poll(&mut self, config: &Config, path: &Path, palette: &Palette) -> Option<PanelAction> {
        self.handle_events(self.window.pump_events(), config, path, palette)
    }

    fn handle_events(
        &mut self,
        events: Vec<WinEvent>,
        config: &Config,
        path: &Path,
        palette: &Palette,
    ) -> Option<PanelAction> {
        for event in events {
            let bounds = self.bounds();
            match event {
                WinEvent::DpiChanged { .. } | WinEvent::Resized => {
                    let (w, h) = self.window.physical_size();
                    if w != 0 && h != 0 {
                        self.surface.resize(w, h, self.window.dpi_scale());
                    }
                    self.dirty = true;
                }
                WinEvent::Quit => return self.request_close(config),
                WinEvent::Escape => {
                    if self.view.editing.take().is_some() {
                        self.select_all = false;
                        self.view.select_all = false;
                        self.view.ime_preedit.clear();
                        self.view.status.clear();
                        self.dirty = true;
                    } else if self.view.search_focused {
                        self.view.search_focused = false;
                        self.select_all = false;
                        self.view.select_all = false;
                        self.view.ime_preedit.clear();
                        self.view.search.clear();
                        self.view.row_offset = 0;
                        self.sync(config);
                        self.dirty = true;
                    } else {
                        return Some(PanelAction::Close);
                    }
                }
                WinEvent::SaveShortcut => {
                    if self.finish_edit(config) {
                        return Some(PanelAction::Save);
                    }
                }
                WinEvent::ImePreedit(preedit)
                    if self.view.editing.is_some() || self.view.search_focused =>
                {
                    if !preedit.is_empty() && self.select_all {
                        if let Some((_, text)) = self.view.editing.as_mut() {
                            text.clear();
                        } else if self.view.search_focused {
                            self.view.search.clear();
                            self.view.row_offset = 0;
                            self.sync(config);
                        }
                        self.select_all = false;
                        self.view.select_all = false;
                    }
                    self.view.ime_preedit = preedit;
                    self.dirty = true;
                }
                WinEvent::TextInput(unit) if self.view.editing.is_some() => {
                    if matches!(unit, 9 | 13) {
                        if self.finish_edit(config) && self.draft.modified() {
                            return Some(PanelAction::Save);
                        }
                    } else if let Some((_, text)) = self.view.editing.as_mut() {
                        match unit {
                            1 => {
                                self.select_all = true;
                                self.view.select_all = true;
                            }
                            3 => {
                                if !text.is_empty() {
                                    let _ = wisland_win32::write_clipboard_text(text);
                                }
                            }
                            8 => {
                                if self.select_all {
                                    text.clear();
                                    self.select_all = false;
                                    self.view.select_all = false;
                                } else {
                                    text.pop();
                                }
                            }
                            22 => {
                                if let Some(paste) = wisland_win32::read_clipboard_text() {
                                    if self.select_all {
                                        text.clear();
                                        self.select_all = false;
                                        self.view.select_all = false;
                                    }
                                    text.extend(
                                        paste
                                            .chars()
                                            .filter(|ch| !ch.is_control())
                                            .take(4096usize.saturating_sub(text.chars().count())),
                                    );
                                }
                            }
                            _ => {
                                if let Some(character) = char::from_u32(unit)
                                    && !character.is_control()
                                    && (self.select_all || text.chars().count() < 4096)
                                {
                                    if self.select_all {
                                        text.clear();
                                        self.select_all = false;
                                        self.view.select_all = false;
                                    }
                                    text.push(character);
                                }
                            }
                        }
                    }
                    self.dirty = true;
                }
                WinEvent::TextInput(unit) if self.view.search_focused => {
                    match unit {
                        1 => {
                            self.select_all = true;
                            self.view.select_all = true;
                        }
                        3 => {
                            if !self.view.search.is_empty() {
                                let _ = wisland_win32::write_clipboard_text(&self.view.search);
                            }
                        }
                        8 => {
                            if self.select_all {
                                self.view.search.clear();
                                self.select_all = false;
                                self.view.select_all = false;
                            } else {
                                self.view.search.pop();
                            }
                            self.view.row_offset = 0;
                            self.sync(config);
                        }
                        13 => {
                            self.view.search_focused = false;
                            self.select_all = false;
                            self.view.select_all = false;
                            self.view.ime_preedit.clear();
                        }
                        22 => {
                            if let Some(paste) = wisland_win32::read_clipboard_text() {
                                if self.select_all {
                                    self.view.search.clear();
                                    self.select_all = false;
                                    self.view.select_all = false;
                                }
                                let avail =
                                    48usize.saturating_sub(self.view.search.chars().count());
                                self.view.search.extend(
                                    paste.chars().filter(|ch| !ch.is_control()).take(avail),
                                );
                                self.view.row_offset = 0;
                                self.sync(config);
                            }
                        }
                        _ => {
                            if let Some(character) = char::from_u32(unit)
                                && !character.is_control()
                                && (self.select_all || self.view.search.chars().count() < 48)
                            {
                                if self.select_all {
                                    self.view.search.clear();
                                    self.select_all = false;
                                    self.view.select_all = false;
                                }
                                self.view.search.push(character);
                                self.view.row_offset = 0;
                                self.sync(config);
                            }
                        }
                    }
                    self.dirty = true;
                }
                WinEvent::MouseWheel { delta, logical } if logical.x < SETTINGS_SIDE_W => {
                    let max = layout_settings_hit_zones(bounds, &self.view).max_category_offset;
                    self.view.category_offset = self
                        .view
                        .category_offset
                        .min(max)
                        .saturating_add_signed(-delta.signum() as isize)
                        .min(max);
                    self.dirty = true;
                }
                WinEvent::MouseWheel { delta, .. } => {
                    let zones = layout_settings_hit_zones(bounds, &self.view);
                    if delta > 0.0 {
                        self.view.row_offset = self.view.row_offset.saturating_sub(1);
                    } else if delta < 0.0
                        && self.view.row_offset + zones.visible_count() < self.view.rows.len()
                    {
                        self.view.row_offset += 1;
                    }
                    self.dirty = true;
                }
                WinEvent::MouseMove { logical, .. } => {
                    if self.view.hover_pos != Some(logical) {
                        self.view.hover_pos = Some(logical);
                        self.dirty = true;
                    }
                }
                WinEvent::MouseDown {
                    button: MouseButton::Left,
                    logical,
                    ..
                } => self.pressed = Some(logical),
                WinEvent::MouseLeave | WinEvent::CancelPointer => {
                    self.pressed = None;
                    if self.view.hover_pos.take().is_some() {
                        self.dirty = true;
                    }
                }
                WinEvent::MouseUp {
                    button: MouseButton::Left,
                    logical,
                    ..
                } => {
                    let Some(start) = self.pressed.take() else {
                        continue;
                    };
                    if (start.x - logical.x).hypot(start.y - logical.y) > 8.0 {
                        continue;
                    }
                    let zones = layout_settings_hit_zones(bounds, &self.view);
                    if zones.hit_close(logical) && zones.hit_close(start) {
                        return self.request_close(config);
                    }
                    // Clicking inside the currently active inline text field keeps it focused
                    // and clears select-all instead of prematurely committing & re-opening it.
                    if let Some((active_key, _)) = self.view.editing.as_ref()
                        && zones.hit_row_action(logical) == Some(active_key.as_str())
                        && zones.hit_row_action(start) == Some(active_key.as_str())
                    {
                        self.select_all = false;
                        self.view.select_all = false;
                        if let Some(ctrl) = zones.control_rect(active_key) {
                            self.window
                                .set_ime_position(ctrl.x + 10.0, ctrl.y + ctrl.h + 4.0);
                        }
                        self.dirty = true;
                        continue;
                    }
                    // A failed save leaves a modified draft. It must not consume
                    // subsequent clicks needed to correct the invalid field.
                    let was_editing = self.view.editing.is_some();
                    if !self.finish_edit(config) {
                        continue;
                    } else if was_editing && self.draft.modified() {
                        // Commit any finished inline edit immediately.
                        return Some(PanelAction::Save);
                    } else if zones.hit_apply(logical) && zones.hit_apply(start) {
                        return Some(PanelAction::Save);
                    } else if zones.hit_open_config(logical) && zones.hit_open_config(start) {
                        self.edit("!open", path, config);
                    } else if zones.hit_search(logical) {
                        self.view.search_focused = true;
                        self.view.ime_preedit.clear();
                        self.select_all = !self.view.search.is_empty();
                        self.view.select_all = self.select_all;
                        if let Some(s) = zones.search {
                            self.window.set_ime_position(s.x + 28.0, s.y + s.h + 4.0);
                        } else {
                            self.window.set_ime_position(logical.x, logical.y + 18.0);
                        }
                    } else {
                        self.view.search_focused = false;
                        self.select_all = false;
                        self.view.select_all = false;
                        self.view.ime_preedit.clear();
                        if let Some(index) = zones.hit_category(logical) {
                            self.view.search.clear();
                            self.select_category(index);
                            self.sync(config);
                        } else if let Some(key) = zones
                            .hit_row_action(logical)
                            .filter(|key| zones.hit_row_action(start) == Some(*key))
                        {
                            if key == "!knowledge_advanced" {
                                self.view.knowledge_advanced = !self.view.knowledge_advanced;
                                self.view.status.clear();
                                if !self.view.knowledge_advanced {
                                    self.view.row_offset = 0;
                                }
                                self.sync(config);
                                continue;
                            }
                            if key == "!knowledge_health" {
                                return Some(PanelAction::CheckConnection);
                            }
                            if key == "!check_update" {
                                return Some(PanelAction::CheckUpdate);
                            }
                            if key == "!install_plugin" {
                                return Some(PanelAction::InstallPlugin);
                            }
                            if key == "!uninstall_plugin" {
                                return Some(PanelAction::UninstallPlugin);
                            }
                            if key == "!reload_plugins" {
                                return Some(PanelAction::ReloadPlugins);
                            }
                            if let Some(text) =
                                settings_input::inline_text(key, &self.view, &self.draft)
                            {
                                let has_text = !text.is_empty();
                                self.view.editing = Some((key.into(), text));
                                self.select_all = has_text;
                                self.view.select_all = has_text;
                                self.view.ime_preedit.clear();
                                self.view.status.clear();
                                if let Some(ctrl) = zones.control_rect(key) {
                                    self.window
                                        .set_ime_position(ctrl.x + 10.0, ctrl.y + ctrl.h + 4.0);
                                } else {
                                    self.window.set_ime_position(logical.x, logical.y + 18.0);
                                }
                            } else {
                                if self.view.rows.iter().any(|row| {
                                    row.key == key && row.control == SettingControl::Dialog
                                }) {
                                    // Paint once before the synchronous native dialog loop.
                                    // edit() resyncs the view on both commit and cancel.
                                    self.view.hover_pos = None;
                                    self.view.modal = true;
                                    self.dirty = true;
                                    self.render(palette);
                                    self.view.modal = false;
                                }
                                self.edit(key, path, config);
                                if self.draft.modified() {
                                    return Some(PanelAction::Save);
                                }
                            }
                        }
                    }
                    self.dirty = true;
                }
                _ => {}
            }
        }
        None
    }

    pub fn render(&mut self, palette: &Palette) {
        if !self.dirty {
            return;
        }
        if self.backdrop_dark != Some(palette.dark) {
            self.view.mica = !self.surface.is_layered() && self.window.set_panel_mica(palette.dark);
            self.backdrop_dark = Some(palette.dark);
        }
        let bounds = self.bounds();
        if bounds.w > 0.0
            && bounds.h > 0.0
            && let Err(error) =
                self.surface
                    .render_settings(bounds, self.window.dpi_scale(), palette, &self.view)
        {
            tracing::warn!(%error,"settings window render failed");
        }
        self.dirty = false;
    }

    fn bounds(&self) -> RectF {
        let (w, h) = self.window.physical_size();
        let dpi = self.window.dpi_scale();
        RectF {
            x: 0.0,
            y: 0.0,
            w: w as f32 / dpi,
            h: h as f32 / dpi,
        }
    }

    fn request_close(&mut self, config: &Config) -> Option<PanelAction> {
        if !self.finish_edit(config) {
            None
        } else if self.draft.modified() {
            Some(PanelAction::SaveAndClose)
        } else {
            Some(PanelAction::Close)
        }
    }

    fn finish_edit(&mut self, config: &Config) -> bool {
        self.select_all = false;
        self.view.select_all = false;
        self.view.ime_preedit.clear();
        let Some((key, value)) = self.view.editing.take() else {
            return true;
        };
        match settings_input::save_inline(&key, &value, &self.view, &mut self.draft) {
            Ok(()) => {
                self.view.status.clear();
                self.sync(config);
                true
            }
            Err(error) => {
                self.view.editing = Some((key, value));
                self.status(error);
                false
            }
        }
    }

    fn select_category(&mut self, category: usize) {
        self.view.category_idx = category.min(SETTINGS_CATEGORIES.len() - 1);
        self.view.row_offset = 0;
        self.view.status.clear();
    }

    fn edit(&mut self, key: &str, path: &Path, config: &Config) {
        self.view.status =
            settings_input::edit(key, &self.view, &mut self.draft, path, &self.window)
                .err()
                .unwrap_or_default();
        self.sync(config);
    }

    fn sync(&mut self, config: &Config) {
        settings_input::sync(Some(&self.draft), config, &mut self.view);
        if self.view.search_focused {
            self.view.category_offset = 0;
        }
        self.view.row_offset = self
            .view
            .row_offset
            .min(self.view.rows.len().saturating_sub(1));
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisland_core::theme::{ThemeMode, ThemeState};

    fn panel(cfg: &Config, category_idx: usize) -> SettingsPanel {
        let window =
            IslandWindow::new_layered(SETTINGS_W, SETTINGS_H, "Settings test", true).unwrap();
        let (w, h) = window.physical_size();
        let surface = LiquidGlassRenderer::new_layered(window.hwnd(), w, h, "").unwrap();
        let mut panel = SettingsPanel {
            window,
            surface,
            _composition: None,
            draft: Draft::new(cfg),
            view: SettingsViewState {
                category_idx,
                ..Default::default()
            },
            dirty: true,
            backdrop_dark: None,
            pressed: None,
            select_all: false,
        };
        panel.sync(cfg);
        panel
    }

    fn click(pt: PointF) -> Vec<WinEvent> {
        vec![
            WinEvent::MouseDown {
                button: MouseButton::Left,
                logical: pt,
                screen: pt,
            },
            WinEvent::MouseUp {
                button: MouseButton::Left,
                logical: pt,
                screen: pt,
            },
        ]
    }

    #[test]
    fn knowledge_disclosure_expands_and_collapses_without_saving() {
        let cfg = Config::default();
        let idx = SETTINGS_CATEGORIES
            .iter()
            .position(|c| c.0 == "knowledge")
            .unwrap();
        let mut panel = panel(&cfg, idx);
        let theme = ThemeState::new(ThemeMode::Dark);
        for expanded in [true, false] {
            let pt = layout_settings_hit_zones(panel.bounds(), &panel.view)
                .control_rect("!knowledge_advanced")
                .unwrap()
                .center();
            assert!(
                panel
                    .handle_events(click(pt), &cfg, Path::new(""), theme.palette())
                    .is_none()
            );
            assert_eq!(panel.view.knowledge_advanced, expanded);
            assert_eq!(
                panel
                    .view
                    .rows
                    .iter()
                    .any(|row| row.key == "knowledge.template"),
                expanded
            );
            assert!(!panel.draft.modified());
            panel.render(theme.palette());
        }
    }

    #[test]
    fn close_commits_city_and_rejects_invalid_input() {
        let cfg = Config::default();
        let mut panel = panel(&cfg, 5);
        let theme = ThemeState::new(ThemeMode::Dark);
        let close = layout_settings_hit_zones(panel.bounds(), &panel.view)
            .close_btn
            .unwrap()
            .center();
        panel.view.editing = Some(("weather.interval_min".into(), "0".into()));
        assert!(
            panel
                .handle_events(vec![WinEvent::Quit], &cfg, Path::new(""), theme.palette())
                .is_none()
        );
        assert!(panel.view.editing.is_some());
        panel.view.editing = Some(("weather.city".into(), "杭州".into()));
        assert!(matches!(
            panel.handle_events(click(close), &cfg, Path::new(""), theme.palette()),
            Some(PanelAction::SaveAndClose)
        ));
        assert_eq!(
            panel.draft.candidate(&cfg).get_str("weather.city"),
            Some("杭州")
        );
    }

    #[test]
    fn invalid_draft_can_be_edited_again() {
        let cfg = Config::default();
        let mut panel = panel(&cfg, 1);
        panel
            .draft
            .config
            .set("hotkeys.toggle", serde_json::json!("A"));
        panel.status("invalid".into());
        let pt = layout_settings_hit_zones(panel.bounds(), &panel.view)
            .control_rect("hotkeys.toggle")
            .unwrap()
            .center();
        let theme = ThemeState::new(ThemeMode::Dark);
        assert!(
            panel
                .handle_events(click(pt), &cfg, Path::new(""), theme.palette())
                .is_none()
        );
        assert_eq!(panel.view.editing.unwrap().1, "A");
    }
}
