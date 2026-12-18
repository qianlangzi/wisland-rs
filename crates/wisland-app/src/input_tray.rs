use tracing::warn;
use wisland_core::theme::ThemeMode;
use wisland_win32::launch_app;
use wisland_win32::tray::{
    CMD_AUTOSTART, CMD_CHECK_UPDATE, CMD_EXIT, CMD_OPEN_LOGS, CMD_SETTINGS, CMD_THEME_AUTO,
    CMD_THEME_DARK, CMD_THEME_LIGHT, CMD_THEME_ROUGE, CMD_THEME_SKY, CMD_TOGGLE_EXPAND,
    CMD_TOGGLE_PASSTHROUGH,
};

use crate::frame_loop::AppState;
use crate::input::page_content_height;
use crate::workers::spawn_update_check;

impl AppState<'_> {
    pub(crate) fn handle_tray_command(&mut self, id: u16) {
        match id {
            CMD_EXIT => self.running = false,
            CMD_SETTINGS => self.settings_request = Some(""),
            CMD_OPEN_LOGS => {
                let base =
                    std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
                let dir = crate::diagnostics::logs_dir(&base);
                let _ = std::fs::create_dir_all(&dir);
                let _ = launch_app(&dir.to_string_lossy());
            }
            CMD_AUTOSTART => {
                let next = !wisland_win32::is_autostart_enabled();
                let _ = wisland_win32::set_autostart_enabled(next);
                self.window
                    .set_tray_menu(crate::config_sync::default_tray_items());
            }
            CMD_CHECK_UPDATE => {
                if self.update_installing {
                    return;
                }
                if self.pending_update.is_some() {
                    self.start_pending_update(std::time::Instant::now());
                    return;
                }
                let configured = self
                    .config
                    .get_str("updates.github_repo")
                    .unwrap_or_default()
                    .trim();
                let repo = if configured.is_empty() {
                    "qianlangzi/wisland-rs".to_owned()
                } else {
                    configured.to_owned()
                };
                spawn_update_check(&self.rt, repo, &self.tx);
            }
            CMD_THEME_AUTO | CMD_THEME_LIGHT | CMD_THEME_DARK | CMD_THEME_ROUGE
            | CMD_THEME_SKY => {
                let mode = match id {
                    CMD_THEME_LIGHT => "light",
                    CMD_THEME_DARK => "dark",
                    CMD_THEME_ROUGE => "rouge",
                    CMD_THEME_SKY => "sky",
                    _ => "auto",
                };
                self.theme.set_mode(ThemeMode::from_str_lossy(mode));
                self.config.set("island.theme", serde_json::json!(mode));
                if let Err(error) = self.config.save(&self.config_path) {
                    warn!(%error, "could not save theme");
                }
                self.dirty = true;
            }
            CMD_TOGGLE_EXPAND => {
                self.geom.set_expanded(
                    !self.geom.expanded,
                    page_content_height(&self.expanded) * self.scale,
                );
                self.dirty = true;
            }
            CMD_TOGGLE_PASSTHROUGH => {
                self.passthrough = !self.passthrough;
                self.window.set_passthrough(self.passthrough);
                self.expanded.home.passthrough = self.passthrough;
                self.config.set(
                    "island.passthrough",
                    serde_json::Value::Bool(self.passthrough),
                );
                let _ = self.config.save(&self.config_path);
                if self.passthrough && self.geom.expanded && !self.expanded.home.pinned {
                    self.geom.set_expanded(
                        false,
                        page_content_height(&self.expanded) * self.scale,
                    );
                }
                self.dirty = true;
            }
            _ => {}
        }
    }
}
