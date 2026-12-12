use std::path::Path;

use wisland_core::{
    config::Config,
    shape::{PointF, RectF},
    theme::Palette,
};
use wisland_render::{
    LiquidGlassRenderer, SETTINGS_CATEGORIES, SettingsViewState, layout_settings_hit_zones,
    settings_view::{SETTINGS_H, SETTINGS_SIDE_W, SETTINGS_W},
};
use wisland_win32::{DirectCompositionHost, IslandWindow, MouseButton, WinEvent};

use crate::settings_input::{self, Draft};

pub enum PanelAction {
    Close,
    Save,
    CheckConnection,
}

pub struct SettingsPanel {
    surface: LiquidGlassRenderer,
    _composition: DirectCompositionHost,
    window: IslandWindow,
    pub draft: Draft,
    view: SettingsViewState,
    dirty: bool,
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
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let w = SETTINGS_W.min(work.w);
        let h = SETTINGS_H.min(work.h);
        let window = IslandWindow::new_panel(w, h, "Wisland 设置")?;
        let (x, y) = (work.x + (work.w - w) / 2.0, work.y + (work.h - h) / 2.0);
        window.set_position((x * dpi).round() as i32, (y * dpi).round() as i32);
        let composition = DirectCompositionHost::new(window.hwnd())?;
        let (width, height) = window.physical_size();
        let surface = unsafe { renderer.popup_surface(composition.visual_ptr(), width, height)? };
        composition.commit()?;
        let draft = Draft::new(config);
        let mut view = SettingsViewState {
            category_idx: category,
            gpu_label: renderer.adapter_name().into(),
            custom_build: Path::new("CUSTOM_BUILD").is_file(),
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

    pub fn saved(&mut self, config: &Config) {
        self.draft = Draft::new(config);
        self.status("已保存并应用".into());
        self.sync(config);
    }

    pub fn category(&self) -> usize {
        self.view.category_idx
    }

    pub fn refresh_font(&mut self, family: &str) {
        if let Err(error) = self.surface.set_font_family(family) {
            tracing::warn!(%error,"could not refresh preferences font");
        }
        self.dirty = true;
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub fn poll(&mut self, config: &Config, path: &Path) -> Option<PanelAction> {
        for event in self.window.pump_events() {
            let bounds = self.bounds();
            match event {
                WinEvent::DpiChanged { .. } | WinEvent::Resized => {
                    let (w, h) = self.window.physical_size();
                    if w != 0 && h != 0 {
                        self.surface.resize(w, h, self.window.dpi_scale());
                    }
                    self.dirty = true;
                }
                WinEvent::Quit => {
                    if self.confirm_close() {
                        return Some(PanelAction::Close);
                    }
                }
                WinEvent::Escape => {
                    if self.view.editing.take().is_some() {
                        self.view.status.clear();
                        self.dirty = true;
                    } else if self.view.search_focused {
                        self.view.search_focused = false;
                        self.view.search.clear();
                        self.dirty = true;
                    } else if self.confirm_close() {
                        return Some(PanelAction::Close);
                    }
                }
                WinEvent::SaveShortcut => {
                    if self.finish_edit(config) {
                        return Some(PanelAction::Save);
                    }
                }
                WinEvent::TextInput(unit) if self.view.editing.is_some() => {
                    if matches!(unit, 9 | 13) {
                        self.finish_edit(config);
                    } else if let Some((_, text)) = self.view.editing.as_mut() {
                        match unit {
                            1 => self.select_all = true,
                            8 => {
                                if self.select_all {
                                    text.clear();
                                    self.select_all = false;
                                } else {
                                    text.pop();
                                }
                            }
                            22 => {
                                if let Some(paste) = wisland_win32::read_clipboard_text() {
                                    if self.select_all {
                                        text.clear();
                                        self.select_all = false;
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
                                if let Some(character) = char::from_u32(u32::from(unit))
                                    && !character.is_control()
                                    && (self.select_all || text.chars().count() < 4096)
                                {
                                    if self.select_all {
                                        text.clear();
                                        self.select_all = false;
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
                        8 => {
                            self.view.search.pop();
                        }
                        13 => {
                            if let Some((index, _)) = layout_settings_hit_zones(bounds, &self.view)
                                .categories
                                .first()
                            {
                                self.select_category(*index);
                                self.sync(config);
                            }
                            self.view.search_focused = false;
                        }
                        _ => {
                            if let Some(character) = char::from_u32(u32::from(unit))
                                && !character.is_control()
                                && self.view.search.chars().count() < 48
                            {
                                self.view.search.push(character);
                            }
                        }
                    }
                    self.dirty = true;
                }
                WinEvent::MouseWheel { delta, logical } if logical.x >= SETTINGS_SIDE_W => {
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
                        if self.confirm_close() {
                            return Some(PanelAction::Close);
                        }
                    } else if !self.finish_edit(config) {
                        continue;
                    } else if zones.hit_apply(logical) && zones.hit_apply(start) {
                        return Some(PanelAction::Save);
                    } else if zones.hit_open_config(logical) && zones.hit_open_config(start) {
                        self.edit("!open", path, config);
                    } else if zones.hit_search(logical) {
                        self.view.search_focused = true;
                    } else {
                        self.view.search_focused = false;
                        if let Some(index) = zones.hit_category(logical) {
                            self.select_category(index);
                            self.sync(config);
                        } else if let Some(key) = zones
                            .hit_row_action(logical)
                            .filter(|key| zones.hit_row_action(start) == Some(*key))
                        {
                            if key == "!knowledge_health" {
                                return Some(PanelAction::CheckConnection);
                            }
                            if let Some(text) =
                                settings_input::inline_text(key, &self.view, &self.draft)
                            {
                                self.view.editing = Some((key.into(), text));
                                self.select_all = true;
                                self.view.status.clear();
                            } else {
                                self.edit(key, path, config);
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

    fn confirm_close(&self) -> bool {
        (!self.view.modified && self.view.editing.is_none())
            || settings_input::choose(&self.window, &["放弃修改".into(), "继续编辑".into()])
                == Some(0)
    }

    fn finish_edit(&mut self, config: &Config) -> bool {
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
        self.view.row_offset = self
            .view
            .row_offset
            .min(self.view.rows.len().saturating_sub(1));
        self.dirty = true;
    }
}
