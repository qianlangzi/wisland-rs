use wisland_win32::{launch_app, read_clipboard_text, write_clipboard_text};

use crate::config_sync::sync_knowledge_views;
use crate::frame_loop::AppState;
use crate::workers::spawn_translation;

pub(crate) fn open_knowledge_in_obsidian(
    config: &wisland_core::config::Config,
    task: &wisland_knowledge::KnowledgeTask,
) {
    let vault_dir = config
        .get_str("knowledge.vault")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| std::path::PathBuf::from(wisland_win32::expand_env_vars(v)));

    if !task.note_path.is_empty()
        && let Some(vault) = &vault_dir
    {
        let full = vault.join(&task.note_path);
        let target = std::fs::canonicalize(&full).unwrap_or(full);
        let clean = target
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('\\', "/");
        if let Ok(url) = reqwest::Url::parse_with_params("obsidian://open", &[("path", clean)]) {
            let _ = launch_app(url.as_str());
            return;
        }
    }

    if task.path.exists() {
        let _ = launch_app(&task.path.to_string_lossy());
        return;
    }

    if let Some(vault) = &vault_dir {
        let clean = vault.to_string_lossy().replace('\\', "/");
        if let Ok(url) = reqwest::Url::parse_with_params("obsidian://open", &[("path", clean)]) {
            let _ = launch_app(url.as_str());
        }
    }
}

impl AppState<'_> {
    pub(crate) fn handle_knowledge_search_char(&mut self, unit: u16) {
        match unit {
            13 => {
                self.expanded.knowledge_search_open = false;
                self.expanded.knowledge_search_select_all = false;
                self.expanded.knowledge_ime_preedit.clear();
                self.window.set_text_focus(false);
            }
            1 => {
                self.expanded.knowledge_search_select_all = true;
            }
            8 => {
                if self.expanded.knowledge_search_select_all {
                    self.expanded.knowledge_query.clear();
                    self.expanded.knowledge_search_select_all = false;
                } else {
                    self.expanded.knowledge_query.pop();
                }
            }
            22 => {
                if let Some(paste) = read_clipboard_text() {
                    if self.expanded.knowledge_search_select_all {
                        self.expanded.knowledge_query.clear();
                        self.expanded.knowledge_search_select_all = false;
                    }
                    let avail = 80usize
                        .saturating_sub(self.expanded.knowledge_query.chars().count());
                    self.expanded.knowledge_query.extend(
                        paste.chars().filter(|ch| !ch.is_control()).take(avail),
                    );
                }
            }
            _ => {
                if let Some(ch) = char::from_u32(u32::from(unit))
                    && !ch.is_control()
                {
                    if self.expanded.knowledge_search_select_all {
                        self.expanded.knowledge_query.clear();
                        self.expanded.knowledge_search_select_all = false;
                    }
                    if self.expanded.knowledge_query.chars().count() < 80 {
                        self.expanded.knowledge_query.push(ch);
                    }
                }
            }
        }
        self.expanded.knowledge_scroll = 0.0;
        if let Some(store) = &self.knowledge_store {
            sync_knowledge_views(store, &mut self.expanded);
        }
        self.dirty = true;
    }

    pub(crate) fn handle_translate_char(&mut self, unit: u16) {
        match unit {
            13 => {
                self.expanded.translate.editing = false;
                self.expanded.translate.select_all = false;
                self.expanded.translate.ime_preedit.clear();
                self.window.set_text_focus(false);
                let text = self.expanded.translate.source_text.clone();
                if !text.trim().is_empty() {
                    spawn_translation(
                        &self.rt,
                        &self.config,
                        text,
                        &mut self.expanded,
                        &self.tx,
                    );
                }
            }
            1 => {
                self.expanded.translate.select_all = true;
            }
            3 => {
                if !self.expanded.translate.source_text.is_empty() {
                    let _ = write_clipboard_text(&self.expanded.translate.source_text);
                }
            }
            8 => {
                if self.expanded.translate.select_all {
                    self.expanded.translate.source_text.clear();
                    self.expanded.translate.select_all = false;
                } else {
                    self.expanded.translate.source_text.pop();
                }
            }
            22 => {
                if let Some(paste) = read_clipboard_text() {
                    if self.expanded.translate.select_all {
                        self.expanded.translate.source_text.clear();
                        self.expanded.translate.select_all = false;
                    }
                    let avail = 4000usize
                        .saturating_sub(self.expanded.translate.source_text.chars().count());
                    self.expanded.translate.source_text.extend(
                        paste
                            .chars()
                            .filter(|ch| !ch.is_control() || *ch == '\n')
                            .take(avail),
                    );
                }
            }
            _ => {
                if let Some(ch) = char::from_u32(u32::from(unit))
                    && !ch.is_control()
                {
                    if self.expanded.translate.select_all {
                        self.expanded.translate.source_text.clear();
                        self.expanded.translate.select_all = false;
                    }
                    if self.expanded.translate.source_text.chars().count() < 4000 {
                        self.expanded.translate.source_text.push(ch);
                    }
                }
            }
        }
        self.dirty = true;
    }
}
