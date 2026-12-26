use wisland_render::PageKey;
use wisland_win32::{launch_app, read_clipboard_text, write_clipboard_text};

use crate::config_sync::{sync_clipboard_views, sync_knowledge_views};
use crate::frame_loop::AppState;
use crate::workers::spawn_translation;

pub(crate) fn open_knowledge_material(
    config: &wisland_core::config::Config,
    task: &wisland_knowledge::KnowledgeTask,
) {
    let vault_dir = crate::knowledge_config::vault_dir(config);
    if !task.note_path.is_empty()
        && let Some(vault) = &vault_dir
        && crate::knowledge_capture::open_note(vault, &task.note_path).is_ok()
    {
        return;
    }

    if task.path.exists() {
        let _ = launch_app(&task.path.to_string_lossy());
        return;
    }

    if let Some(vault) = &vault_dir {
        if wisland_knowledge::is_obsidian_vault(vault) {
            let clean = vault.to_string_lossy().replace('\\', "/");
            if let Ok(url) = reqwest::Url::parse_with_params("obsidian://open", &[("path", clean)])
            {
                let _ = launch_app(url.as_str());
            }
        } else {
            let _ = launch_app(&vault.to_string_lossy());
        }
    }
}

impl AppState<'_> {
    pub(crate) fn handle_search_char(&mut self, unit: u32) {
        if unit == 13 {
            self.expanded.end_search_edit();
            self.window.set_text_focus(false);
        } else {
            let mut selected = self.expanded.search_select_all;
            let paste = (unit == 22).then(read_clipboard_text).flatten();
            let changed = edit_search_query(
                self.expanded.search_query_mut(),
                &mut selected,
                unit,
                paste.as_deref(),
            );
            self.expanded.search_select_all = selected;
            if changed {
                self.refresh_search();
            }
        }
        self.dirty = true;
    }

    pub(crate) fn refresh_search(&mut self) {
        if self.expanded.active_tab == PageKey::Clipboard {
            self.expanded.clipboard_scroll = 0.0;
            self.expanded.clipboard_hover = None;
            if let Some(store) = &self.clip_store {
                sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
            }
            return;
        }
        self.expanded.knowledge_scroll = 0.0;
        if let Some(store) = &self.knowledge_store {
            sync_knowledge_views(store, &mut self.expanded);
        }
    }

    pub(crate) fn handle_translate_char(&mut self, unit: u32) {
        match unit {
            13 => {
                self.expanded.translate.editing = false;
                self.expanded.translate.select_all = false;
                self.expanded.translate.ime_preedit.clear();
                self.window.set_text_focus(false);
                let text = self.expanded.translate.source_text.clone();
                if !text.trim().is_empty() {
                    spawn_translation(&self.rt, &self.config, text, &mut self.expanded, &self.tx);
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
                if let Some(ch) = char::from_u32(unit)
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

fn edit_search_query(
    query: &mut String,
    selected: &mut bool,
    unit: u32,
    paste: Option<&str>,
) -> bool {
    match unit {
        1 => {
            *selected = true;
            return false;
        }
        8 if !*selected => return query.pop().is_some(),
        8 => query.clear(),
        22 => {
            let Some(text) = paste else { return false };
            if *selected {
                query.clear();
            }
            let available = 80usize.saturating_sub(query.chars().count());
            query.extend(text.chars().filter(|ch| !ch.is_control()).take(available));
        }
        _ => {
            let Some(ch) = char::from_u32(unit).filter(|ch| !ch.is_control()) else {
                return false;
            };
            if *selected {
                query.clear();
            }
            if query.chars().count() >= 80 {
                return false;
            }
            query.push(ch);
        }
    }
    *selected = false;
    true
}

#[test]
fn clipboard_search_edits_committed_characters_and_selection() {
    let mut query = String::new();
    let mut selected = false;
    for ch in "中文A".chars() {
        assert!(edit_search_query(
            &mut query,
            &mut selected,
            ch as u32,
            None
        ));
    }
    edit_search_query(&mut query, &mut selected, 8, None);
    assert_eq!(query, "中文");
    edit_search_query(&mut query, &mut selected, 1, None);
    edit_search_query(&mut query, &mut selected, 22, Some("Rust\n测试"));
    assert_eq!(query, "Rust测试");
    edit_search_query(&mut query, &mut selected, 1, None);
    edit_search_query(&mut query, &mut selected, 8, None);
    assert!(query.is_empty() && !selected);
}
