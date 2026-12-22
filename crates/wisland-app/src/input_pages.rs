use std::time::{Duration, Instant};

use tracing::warn;
use wisland_core::shape::PointF;
use wisland_render::{
    ClipboardTarget, ExpandedHitZones, HomeTarget, PageKey, WeatherAction,
    layout_expanded_hit_zones,
};
use wisland_services::translate::{LANGUAGES, TranslateEngine};
use wisland_win32::{
    TrayMenuItem, clipboard_sequence, pick_open_file, prompt_text, read_clipboard_text, view_text,
    write_clipboard_text,
};

use crate::config_sync::{
    activation_task, body_bounds, sync_clipboard_views, sync_knowledge_views,
};
use crate::frame_loop::AppState;
use crate::home_state;
use crate::input::page_content_height;
use crate::input_inline::open_knowledge_material;
use crate::knowledge_capture;
use crate::weather_ui;
use crate::workers::{AsyncMsg, MediaCommand, spawn_translation};

impl<'a> AppState<'a> {
    pub(crate) fn handle_right_click(&mut self, logical: PointF, now: Instant) {
        let body = body_bounds(&self.placement.to_client(&self.geom));
        let logical = self.expanded.layout_point(body, logical);
        let zones = layout_expanded_hit_zones(body, &self.expanded);
        if self.geom.expanded
            && let Some(HomeTarget::Launcher(index)) = zones
                .home
                .and_then(|home| home.hit(logical, &self.expanded.home))
        {
            self.handle_launcher_context_menu(index);
        } else if self.geom.expanded
            && let Some(WeatherAction::City(index)) = zones.hit_weather(logical)
            && let Some(city) = self.weather_cities.get(index)
        {
            let result =
                weather_ui::pick_city(&self.window, &self.config, city).and_then(|candidate| {
                    if candidate != self.config {
                        let pin_changed = candidate.get("weather.pinned_city")
                            != self.config.get("weather.pinned_city");
                        candidate
                            .save(&self.config_path)
                            .map_err(|error| error.to_string())?;
                        self.apply_previous =
                            Some(std::mem::replace(&mut self.config, candidate));
                        if pin_changed {
                            self.weather_pending_selection =
                                Some(weather_ui::primary(&self.config));
                        }
                    }
                    Ok(())
                });
            if let Err(error) = result {
                self.expanded.m4.weather_status = error;
                self.weather_status_until = Some(now + Duration::from_secs(4));
            }
            self.dirty = true;
        } else if self.geom.expanded
            && let Some(id) = zones.hit_clipboard_card(logical)
            && let Some(store) = &mut self.clip_store
            && let Some(item) = store.items().iter().find(|item| item.id == id)
        {
            let pin = if item.pinned { "取消置顶" } else { "置顶" };
            let action = self.window.choose_menu(&[
                TrayMenuItem::Command {
                    id: 1,
                    label: pin.into(),
                },
                TrayMenuItem::Command {
                    id: 2,
                    label: "删除条目".into(),
                },
            ]);
            match action {
                Some(1) => store.toggle_pin(id),
                Some(2) => store.remove(id),
                _ => return,
            }
            if let Err(error) = store.save(&self.clip_path) {
                warn!(%error, "could not save clipboard history");
            }
            sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
            self.dirty = true;
        } else if self.geom.expanded
            && let Some(id) = zones.hit_knowledge_card(logical)
            && let Some(store) = &mut self.knowledge_store
            && let Ok(Some(task)) = store.get(id)
        {
            if let Err(error) =
                knowledge_capture::card_menu(&self.window, store, &task, &self.config)
            {
                let _ = self.tx.send(AsyncMsg::Captured(error, false));
            }
            sync_knowledge_views(store, &mut self.expanded);
            self.dirty = true;
        } else {
            self.window.show_context_menu();
        }
    }

    fn handle_launcher_context_menu(&mut self, index: usize) {
        let current_name = self
            .expanded
            .home
            .launcher
            .iter()
            .find(|tile| tile.index == index)
            .map(|tile| tile.name.clone())
            .unwrap_or_default();
        let action = self.window.choose_menu(&[
            TrayMenuItem::Command {
                id: 1,
                label: "打开".into(),
            },
            TrayMenuItem::Separator,
            TrayMenuItem::Command {
                id: 2,
                label: "重命名…".into(),
            },
            TrayMenuItem::Command {
                id: 3,
                label: "从启动器移除".into(),
            },
        ]);
        match action {
            Some(1) => {
                let _ = home_state::launch_home_item(&self.config, index);
            }
            Some(2) => {
                if let Some(name) =
                    prompt_text(self.window.hwnd(), "重命名应用", &current_name, false)
                    && home_state::rename_launcher_item(&mut self.config, index, &name)
                {
                    let _ = self.config.save(&self.config_path);
                    self.expanded.home.launcher = home_state::extract_home_launchers(&self.config);
                    self.launcher_icons_pending = true;
                    self.dirty = true;
                }
            }
            Some(3) => {
                if home_state::remove_launcher_item(&mut self.config, index) {
                    let _ = self.config.save(&self.config_path);
                    self.expanded.home.launcher = home_state::extract_home_launchers(&self.config);
                    self.launcher_icons_pending = true;
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_expanded_click(
        &mut self,
        zones: &ExpandedHitZones,
        logical: PointF,
        now: Instant,
    ) {
        if zones.hit_settings(logical) {
            self.settings_request = Some(if self.expanded.active_tab == PageKey::Knowledge {
                "knowledge"
            } else {
                ""
            });
        } else if zones.hit_knowledge_search_clear(logical) {
            self.expanded.knowledge_query.clear();
            self.expanded.knowledge_search_open = false;
            self.expanded.knowledge_search_select_all = false;
            self.expanded.knowledge_scroll = 0.0;
            self.window.set_text_focus(false);
            if let Some(store) = &self.knowledge_store {
                sync_knowledge_views(store, &mut self.expanded);
            }
            self.dirty = true;
        } else if zones.hit_search(logical) {
            self.expanded.knowledge_search_open = true;
            self.expanded.knowledge_search_select_all = false;
            self.hover_leave_at = None;
            if let Some(sr) = zones.knowledge_search_btn {
                // Anchor IME below the expanded search input box.
                let x = (sr.x + sr.w - 160.0).max(16.0);
                self.window.set_ime_position(x, sr.y + sr.h + 4.0);
            }
            self.window.set_text_focus(true);
            self.dirty = true;
        } else if zones.hit_tab(logical).is_some() {
            // Ignore releases which started outside the navigation strip.
            return;
        } else if let PageKey::Plugin(plugin_id) = self.expanded.active_tab {
            if let Some(btn_id) = zones.hit_plugin_button(logical) {
                let btn_id = btn_id.to_owned();
                self.handle_plugin_event(
                    plugin_id,
                    wisland_sdk::PluginEvent::Click { id: btn_id },
                    now,
                );
            } else if let Some((slider_id, value)) = zones.hit_plugin_slider(logical) {
                let slider_id = slider_id.to_owned();
                self.handle_plugin_event(
                    plugin_id,
                    wisland_sdk::PluginEvent::SliderChange {
                        id: slider_id,
                        value,
                    },
                    now,
                );
            }
        } else if let Some(action) = zones.hit_weather(logical) {
            self.handle_weather_action(action, now);
        } else if let Some(action) = zones.hit_message_action(logical) {
            self.handle_message_action(action);
        } else if let Some(kind) = zones.hit_message(logical) {
            self.activations.request(
                &self.rt,
                &self.tx,
                kind,
                true,
                now,
                activation_task(&self.config, kind),
            );
        } else if let Some(target) = zones
            .home
            .and_then(|home| home.hit(logical, &self.expanded.home))
        {
            self.handle_home_target(target, now);
        } else if let Some(action) = zones.hit_stocks(logical) {
            self.handle_stocks_action(action);
        } else if zones.hit_stock_research_report(logical)
            && let Some(report) = &self.research_report
        {
            view_text(self.window.hwnd(), "个股研究报告", report);
        } else if let Some(action) = zones.hit_control(logical, &self.expanded.m4) {
            self.handle_control_action(action);
        } else if zones.knowledge_banner_btn.is_some_and(|r| {
            logical.x >= r.x && logical.x <= r.x + r.w && logical.y >= r.y && logical.y <= r.y + r.h
        }) {
            self.settings_request = Some("knowledge");
            self.dirty = true;
        } else if let Some(filter) = zones.hit_knowledge_filter(logical) {
            self.expanded.knowledge_filter = filter.to_owned();
            self.expanded.knowledge_offset = 0;
            self.expanded.knowledge_scroll = 0.0;
            if let Some(store) = &self.knowledge_store {
                sync_knowledge_views(store, &mut self.expanded);
            }
            self.dirty = true;
        } else if let Some(id) = zones.hit_knowledge_card(logical)
            && let Some(task) = self
                .knowledge_store
                .as_ref()
                .and_then(|store| store.get(id).ok().flatten())
        {
            if self.expanded.knowledge_search_open {
                self.expanded.knowledge_search_open = false;
                self.expanded.knowledge_search_select_all = false;
                self.window.set_text_focus(false);
            }
            open_knowledge_material(&self.config, &task);
            self.dirty = true;
        } else if let Some(target) = zones.hit_clipboard_target(logical) {
            self.handle_clipboard_target(target, now);
        } else if self.handle_translate_click(zones, logical) {
            // Handled by translation controls.
        } else if self.expanded.translate.editing || self.expanded.knowledge_search_open {
            self.expanded.translate.editing = false;
            self.expanded.translate.select_all = false;
            self.expanded.knowledge_search_open = false;
            self.expanded.knowledge_search_select_all = false;
            self.window.set_text_focus(false);
            self.dirty = true;
        }
    }

    fn handle_weather_action(&mut self, action: WeatherAction, now: Instant) {
        match action {
            WeatherAction::City(index) => {
                self.weather_selected = index;
                weather_ui::sync_views(
                    &self.weather_cities,
                    &self.weather_data,
                    self.weather_selected,
                    &mut self.expanded,
                    &mut self.compact,
                );
            }
            WeatherAction::Add if !self.weather_add_busy => {
                if let Some(query) = prompt_text(
                    self.window.hwnd(),
                    "添加城市 · 城市名 / 纬度,经度",
                    "",
                    false,
                ) {
                    let query = query.trim().to_owned();
                    if !query.is_empty() {
                        self.weather_add_busy = true;
                        self.weather_status_until = None;
                        self.expanded.m4.weather_status = format!("正在查找 {query}…");
                        let tx = self.tx.clone();
                        self.rt.spawn(async move {
                            let result = weather_ui::resolve_city(&query).await;
                            let _ = tx.send(AsyncMsg::WeatherCityAdded(result));
                        });
                    }
                }
            }
            WeatherAction::More => {
                if let Some(city) = weather_ui::choose_city(&self.window, &self.config)
                    && let Some(index) = self
                        .weather_cities
                        .iter()
                        .position(|entry| weather_ui::same_city(entry, &city))
                {
                    self.weather_selected = index;
                    weather_ui::sync_views(
                        &self.weather_cities,
                        &self.weather_data,
                        self.weather_selected,
                        &mut self.expanded,
                        &mut self.compact,
                    );
                }
            }
            WeatherAction::Refresh => {
                self.weather_refresh = true;
                if !self.weather_add_busy {
                    self.expanded.m4.weather_status = "正在刷新…".into();
                    self.weather_status_until = Some(now + Duration::from_secs(2));
                }
            }
            WeatherAction::Add => {}
        }
        self.dirty = true;
    }

    fn handle_message_action(&mut self, action: usize) {
        if action == 1 {
            for (_, _, count) in &mut self.expanded.m4.msg_counts {
                *count = 0;
            }
            self.expanded.m4.msg_history.clear();
            self.compact.badges.clear();
            self.expanded.msg_badge_count = 0;
        } else {
            let mut items: Vec<TrayMenuItem> = crate::settings_input::MESSAGE_MODULES
                .iter()
                .enumerate()
                .map(|(i, (key, label))| {
                    let active = self.message_kinds.iter().any(|k| k == key);
                    TrayMenuItem::Command {
                        id: (i + 1) as u16,
                        label: if active {
                            format!("✓ {label}")
                        } else {
                            format!("+ {label}")
                        },
                    }
                })
                .collect();
            let settings_id = (items.len() + 1) as u16;
            items.push(TrayMenuItem::Separator);
            items.push(TrayMenuItem::Command {
                id: settings_id,
                label: "更多消息设置...".into(),
            });
            if let Some(choice) = self.window.choose_menu(&items) {
                if choice == settings_id {
                    self.settings_request = Some("notify");
                } else if let Some(&(key, _)) =
                    crate::settings_input::MESSAGE_MODULES.get((choice - 1) as usize)
                {
                    let mut mods =
                        crate::config_sync::extract_string_list(&self.config, "notify.modules");
                    if let Some(pos) = mods.iter().position(|k| k == key) {
                        if mods.len() > 1 {
                            mods.remove(pos);
                            if key == "dsh" {
                                self.config.set("dsh.enabled", serde_json::json!(false));
                            }
                        }
                    } else {
                        mods.push(key.to_owned());
                        if key == "dsh" {
                            self.config.set("dsh.enabled", serde_json::json!(true));
                        }
                    }
                    self.config.set("notify.modules", serde_json::json!(mods));
                    let _ = self.config.save(&self.config_path);
                    crate::config_sync::sync_message_modules(
                        &self.config,
                        &mut self.expanded,
                        &mut self.compact,
                        &mut self.message_kinds,
                        &mut self.body_preview,
                    );
                    self.notify_worker.abort();
                    self.notify_worker =
                        crate::workers::spawn_notifications(&self.rt, &self.config, &self.tx);
                }
            }
        }
        self.dirty = true;
    }

    fn handle_home_target(&mut self, target: HomeTarget, now: Instant) {
        match target {
            HomeTarget::Previous if !self.expanded.home.can_prev => return,
            HomeTarget::Play if !self.expanded.home.can_play_pause => return,
            HomeTarget::Next if !self.expanded.home.can_next => return,
            // Only a captured press on the timeline can commit a seek.
            HomeTarget::Seek => return,
            HomeTarget::Previous => {
                let _ = self.media_tx.send(MediaCommand::Previous {
                    app: self.media_app_id.clone(),
                    title: self.compact.media_title.clone(),
                });
            }
            HomeTarget::Play => {
                self.request_playback(
                    self.media_app_id.clone(),
                    self.compact.media_title.clone(),
                    now,
                );
            }
            HomeTarget::Next => {
                let _ = self.media_tx.send(MediaCommand::Next {
                    app: self.media_app_id.clone(),
                    title: self.compact.media_title.clone(),
                });
            }
            HomeTarget::Pet => {
                self.pet.tap(now);
                self.dirty = true;
            }
            HomeTarget::Pin => {
                let new_pinned = !self.expanded.home.pinned;
                let new_mode = if new_pinned { "always" } else { "hover" };
                self.isl_cfg.expand_mode = new_mode.to_owned();
                self.expanded.home.pinned = new_pinned;
                self.config.set(
                    "island.expand_mode",
                    serde_json::Value::String(new_mode.to_owned()),
                );
                self.config
                    .set("island.pinned", serde_json::Value::Bool(new_pinned));
                let _ = self.config.save(&self.config_path);
                self.hover_enter_at = None;
                self.hover_leave_at = None;
                self.dirty = true;
            }
            HomeTarget::Passthrough => {
                self.passthrough = !self.passthrough;
                self.window.set_passthrough(self.passthrough);
                self.expanded.home.passthrough = self.passthrough;
                self.config.set(
                    "island.passthrough",
                    serde_json::Value::Bool(self.passthrough),
                );
                let _ = self.config.save(&self.config_path);
                if self.passthrough && self.geom.expanded && !self.expanded.home.pinned {
                    self.geom
                        .set_expanded(false, page_content_height(&self.expanded) * self.scale);
                }
                self.dirty = true;
            }
            HomeTarget::Mute => {
                let next_muted = !self.expanded.home.muted;
                if self.audio.set_muted(next_muted) {
                    self.expanded.home.muted = next_muted;
                    self.compact.muted = next_muted;
                    self.last_vol_key = Some((self.expanded.volume_pct, next_muted));
                    self.dirty = true;
                }
            }
            HomeTarget::Settings => {
                self.settings_request = Some("");
            }
            HomeTarget::TimerPreset(mins) => {
                let chosen = if mins > 0 {
                    Some((mins * 60, mins == 5))
                } else {
                    wisland_win32::prompt_duration(self.window.hwnd(), 15 * 60)
                };
                if let Some((total_s, is_break)) = chosen {
                    self.pomodoro.start_seconds(total_s, is_break, now);
                    let view = self.pomodoro.view();
                    self.compact.timer = view.clone();
                    self.expanded.home.timer = view;
                    self.dirty = true;
                }
            }
            HomeTarget::TimerToggle => {
                self.pomodoro.toggle_pause(now);
                let view = self.pomodoro.view();
                self.compact.timer = view.clone();
                self.expanded.home.timer = view;
                self.dirty = true;
            }
            HomeTarget::TimerReset => {
                self.pomodoro.reset();
                self.compact.timer = None;
                self.expanded.home.timer = None;
                self.dirty = true;
            }
            HomeTarget::AddLauncher => {
                if let Some(path) = pick_open_file(self.window.hwnd(), "添加应用或文件")
                    && home_state::add_launcher_item(&mut self.config, &path)
                {
                    let _ = self.config.save(&self.config_path);
                    self.expanded.home.launcher = home_state::extract_home_launchers(&self.config);
                    self.launcher_icons_pending = true;
                    self.dirty = true;
                }
            }
            HomeTarget::Launcher(index) => {
                let _ = home_state::launch_home_item(&self.config, index);
            }
        }
    }

    fn handle_clipboard_target(&mut self, target: ClipboardTarget, now: Instant) {
        let Some(store) = &mut self.clip_store else {
            return;
        };
        match target {
            ClipboardTarget::Clear => {
                if store.clear_unpinned() {
                    if let Err(error) = store.save(&self.clip_path) {
                        warn!(%error, "could not save clipboard history");
                    }
                    self.expanded.clipboard_scroll = 0.0;
                    sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
                    self.dirty = true;
                }
            }
            ClipboardTarget::Pin(clip_id) => {
                store.toggle_pin(&clip_id);
                if let Err(error) = store.save(&self.clip_path) {
                    warn!(%error, "could not save clipboard history");
                }
                sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
                self.dirty = true;
            }
            ClipboardTarget::Delete(clip_id) => {
                store.remove(&clip_id);
                if let Err(error) = store.save(&self.clip_path) {
                    warn!(%error, "could not save clipboard history");
                }
                sync_clipboard_views(store, &self.clip_path, &mut self.expanded);
                self.dirty = true;
            }
            ClipboardTarget::Copy(clip_id) => {
                if let Some(item) = store.items().iter().find(|item| item.id == clip_id)
                    && item.copy_to_clipboard(&self.clip_path)
                {
                    self.last_clip_sequence = clipboard_sequence();
                    self.expanded.clipboard_copied_id = Some(clip_id);
                    self.clipboard_copied_until = Some(now + Duration::from_millis(900));
                    self.dirty = true;
                }
            }
        }
    }

    fn apply_translate_config_change(&mut self) {
        let _ = self.config.save(&self.config_path);
        crate::translation::sync_view(&self.config, &mut self.expanded.translate);
        let src = self.expanded.translate.source_text.clone();
        if !src.trim().is_empty() {
            spawn_translation(&self.rt, &self.config, src, &mut self.expanded, &self.tx);
        }
        self.dirty = true;
    }

    fn handle_translate_click(&mut self, zones: &ExpandedHitZones, logical: PointF) -> bool {
        if zones.hit_translate_src_lang(logical) && !self.expanded.translate.busy {
            let mut labels: Vec<String> = Vec::with_capacity(LANGUAGES.len() + 1);
            labels.push("自动检测".to_owned());
            labels.extend(LANGUAGES.iter().map(|l| l.label.to_owned()));
            if let Some(idx) = crate::settings_input::choose(&self.window, &labels) {
                let code = if idx == 0 {
                    "auto"
                } else {
                    LANGUAGES[idx - 1].code
                };
                self.config
                    .set("translate.source_language", serde_json::json!(code));
                self.apply_translate_config_change();
            }
            true
        } else if zones.hit_translate_dst_lang(logical) && !self.expanded.translate.busy {
            let labels: Vec<String> = LANGUAGES.iter().map(|l| l.label.to_owned()).collect();
            if let Some(idx) = crate::settings_input::choose(&self.window, &labels) {
                let code = LANGUAGES[idx].code;
                self.config
                    .set("translate.target_language", serde_json::json!(code));
                self.apply_translate_config_change();
            }
            true
        } else if zones.hit_translate_swap(logical) && !self.expanded.translate.busy {
            let cur_src = self.expanded.translate.source_lang_code.clone();
            let cur_dst = self.expanded.translate.target_lang_code.clone();
            let (new_src, new_dst) = if cur_src == "auto" {
                let flipped = if matches!(cur_dst.as_str(), "zh-CN" | "zh-TW") {
                    "en"
                } else {
                    "zh-CN"
                };
                ("auto".to_owned(), flipped.to_owned())
            } else {
                (cur_dst, cur_src)
            };
            self.config
                .set("translate.source_language", serde_json::json!(new_src));
            self.config
                .set("translate.target_language", serde_json::json!(new_dst));
            self.apply_translate_config_change();
            true
        } else if zones.hit_translate_engine(logical) && !self.expanded.translate.busy {
            let next = TranslateEngine::from_id(&self.expanded.translate.engine_id).next();
            self.config
                .set("translate.engine", serde_json::json!(next.id()));
            self.apply_translate_config_change();
            true
        } else if zones.hit_translate_copy(logical) {
            if write_clipboard_text(&self.expanded.translate.result_text) {
                self.expanded.translate.copied = true;
                self.dirty = true;
            }
            true
        } else if zones.hit_translate_submit(logical) && !self.expanded.translate.busy {
            self.expanded.translate.editing = false;
            self.expanded.translate.select_all = false;
            self.window.set_text_focus(false);
            let text = self.expanded.translate.source_text.clone();
            spawn_translation(&self.rt, &self.config, text, &mut self.expanded, &self.tx);
            self.dirty = true;
            true
        } else if zones.hit_translate_source(logical) && !self.expanded.translate.busy {
            self.expanded.translate.editing = true;
            self.expanded.translate.select_all = false;
            self.hover_leave_at = None;
            if let Some(src_r) = zones.translate_source {
                self.window
                    .set_ime_position(src_r.x + 16.0, src_r.y + 54.0);
            }
            self.window.set_text_focus(true);
            self.dirty = true;
            true
        } else if zones.hit_translate_clipboard(logical) {
            self.expanded.translate.editing = false;
            self.expanded.translate.select_all = false;
            self.window.set_text_focus(false);
            if let Some(txt) = read_clipboard_text() {
                spawn_translation(&self.rt, &self.config, txt, &mut self.expanded, &self.tx);
                self.dirty = true;
            }
            true
        } else {
            false
        }
    }
}
