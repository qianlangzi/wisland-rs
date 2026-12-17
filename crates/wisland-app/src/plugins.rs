//! Plugin host registry (`PluginManager`) for Route-A source-level plugins.
//!
//! To register a new plugin, add its crate to `Cargo.toml` and register it in
//! [`PluginManager::with_default_plugins`] — no changes to Wisland's core
//! island body, DirectComposition, or Direct2D renderer are needed.

use wisland_core::config::Config;
use wisland_render::{ExpandedRenderState, PageKey};
use wisland_sdk::{
    IslandPlugin, PluginContext, PluginEffect, PluginEvent, PluginMeta, PluginTabInfo, PluginView,
};

struct RegisteredPlugin {
    meta: PluginMeta,
    instance: Box<dyn IslandPlugin>,
}

/// Manages all registered feature plugins and bridges them to Wisland's host loop.
pub(crate) struct PluginManager {
    plugins: Vec<RegisteredPlugin>,
}

impl PluginManager {
    pub(crate) fn new() -> Self {
        Self {
            plugins: Vec::new(),
        }
    }

    /// Registers all compiled-in feature plugins.
    ///
    /// Third-party contributors add their plugin here (1 line).
    pub(crate) fn with_default_plugins() -> Self {
        let mut mgr = Self::new();
        mgr.register(wisland_plugin_habit::HabitPlugin::new());
        mgr
    }

    /// Registers a plugin instance. Duplicate IDs are ignored to keep tab keys unique.
    pub(crate) fn register<P: IslandPlugin + 'static>(&mut self, plugin: P) {
        let meta = plugin.meta();
        if self.plugins.iter().any(|p| p.meta.id == meta.id) {
            tracing::warn!(plugin_id = meta.id, "duplicate plugin id ignored");
            return;
        }
        self.plugins.push(RegisteredPlugin {
            meta,
            instance: Box::new(plugin),
        });
    }

    /// Returns lightweight tab metadata for the navigation bar.
    pub(crate) fn tab_infos(&self) -> Vec<PluginTabInfo> {
        self.plugins
            .iter()
            .map(|p| PluginTabInfo::from(p.meta))
            .collect()
    }

    /// Returns full metadata for all registered plugins (used in Settings).
    pub(crate) fn metas(&self) -> Vec<PluginMeta> {
        self.plugins.iter().map(|p| p.meta).collect()
    }

    /// Runs `init` once for every registered plugin.
    pub(crate) fn init_all(
        &mut self,
        now_secs: f64,
        config: &Config,
    ) -> Vec<(&'static str, PluginEffect)> {
        let mut all_effects = Vec::new();
        for entry in &mut self.plugins {
            let cfg = plugin_config_value(config, entry.meta.id);
            let mut ctx = PluginContext::new(now_secs, 0.0, false, &cfg);
            entry.instance.init(&mut ctx);
            for effect in ctx.take_effects() {
                all_effects.push((entry.meta.id, effect));
            }
        }
        all_effects
    }

    /// Advances all plugins by `dt` seconds.
    ///
    /// Returns `(needs_repaint, effects)`.
    pub(crate) fn tick_all(
        &mut self,
        now_secs: f64,
        dt: f32,
        active_plugin_id: Option<&'static str>,
        config: &Config,
    ) -> (bool, Vec<(&'static str, PluginEffect)>) {
        let mut dirty = false;
        let mut all_effects = Vec::new();
        for entry in &mut self.plugins {
            let is_active = active_plugin_id == Some(entry.meta.id);
            let cfg = plugin_config_value(config, entry.meta.id);
            let mut ctx = PluginContext::new(now_secs, dt, is_active, &cfg);
            if entry.instance.tick(&mut ctx) && is_active {
                dirty = true;
            }
            for effect in ctx.take_effects() {
                all_effects.push((entry.meta.id, effect));
            }
        }
        (dirty, all_effects)
    }

    /// Dispatches an interaction or lifecycle event to a specific plugin.
    pub(crate) fn dispatch_event(
        &mut self,
        plugin_id: &'static str,
        event: PluginEvent,
        now_secs: f64,
        is_active: bool,
        config: &Config,
    ) -> (bool, Vec<(&'static str, PluginEffect)>) {
        let Some(entry) = self.plugins.iter_mut().find(|p| p.meta.id == plugin_id) else {
            return (false, Vec::new());
        };
        let cfg = plugin_config_value(config, plugin_id);
        let mut ctx = PluginContext::new(now_secs, 0.0, is_active, &cfg);
        let changed = entry.instance.on_event(event, &mut ctx);
        let effects = ctx
            .take_effects()
            .into_iter()
            .map(|e| (entry.meta.id, e))
            .collect();
        (changed, effects)
    }

    /// Builds the current view for `active_tab` if it is a registered plugin tab.
    pub(crate) fn build_view(&self, active_tab: PageKey) -> Option<PluginView> {
        let PageKey::Plugin(id) = active_tab else {
            return None;
        };
        self.plugins
            .iter()
            .find(|p| p.meta.id == id)
            .map(|p| p.instance.view())
    }

    /// Rebuilds `expanded.plugin_view` when the active tab is a plugin tab.
    pub(crate) fn sync_active_view(&self, expanded: &mut ExpandedRenderState) {
        expanded.plugin_view = self.build_view(expanded.active_tab);
    }

    /// Looks up the glyph for a plugin id (used for banner notifications).
    pub(crate) fn glyph_for(&self, plugin_id: &str) -> char {
        self.plugins
            .iter()
            .find(|p| p.meta.id == plugin_id)
            .map(|p| p.meta.glyph)
            .unwrap_or(wisland_core::theme::Glyphs::BOLT)
    }
}

fn plugin_config_value(config: &Config, plugin_id: &str) -> serde_json::Value {
    let key = format!("plugins.{plugin_id}");
    config
        .get(&key)
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_plugins_register_and_build_views() {
        let mut mgr = PluginManager::with_default_plugins();
        let tabs = mgr.tab_infos();
        assert!(tabs.iter().any(|t| t.id == "habit"));

        let cfg = Config::default();
        let _ = mgr.init_all(0.0, &cfg);
        let view = mgr.build_view(PageKey::Plugin("habit"));
        assert!(view.is_some());
        assert!(mgr.build_view(PageKey::Home).is_none());
    }
}
