//! Plugin host registry (`PluginManager`) for Route-A source-level plugins.
//!
//! To register a new plugin, add its crate to `Cargo.toml` and register it in
//! [`PluginManager::with_default_plugins`] — no changes to Wisland's core
//! island body, DirectComposition, or Direct2D renderer are needed.

use std::path::Path;

use wisland_core::config::Config;
use wisland_render::{ExpandedRenderState, PageKey};
use wisland_sdk::{
    IslandPlugin, PluginContext, PluginEffect, PluginEvent, PluginMeta, PluginTabInfo, PluginView,
};

use crate::plugin_runtime;

/// Effects retain their source plugin while the host applies them.
pub(crate) type PluginEffects = Vec<(&'static str, PluginEffect)>;

struct RegisteredPlugin {
    meta: PluginMeta,
    instance: Box<dyn IslandPlugin>,
}

/// Manages all registered feature plugins and bridges them to Wisland's host loop.
pub(crate) struct PluginManager {
    plugins: Vec<RegisteredPlugin>,
}

impl PluginManager {
    pub(crate) fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    pub(crate) fn new() -> Self {
        Self {
            plugins: Vec::new(),
        }
    }

    /// Registers all compiled-in feature plugins and scans external `plugins/` scripts.
    ///
    /// Third-party Rust contributors add their plugin here (1 line).
    pub(crate) fn with_default_plugins() -> Self {
        let mut mgr = Self::new();
        for ext in plugin_runtime::scan_external_plugins(&plugin_runtime::plugins_dir()) {
            mgr.register(ext);
        }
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
            .map(|p| PluginTabInfo::from(&p.meta))
            .collect()
    }

    /// Returns full metadata for all registered plugins (used in Settings).
    pub(crate) fn metas(&self) -> Vec<PluginMeta> {
        self.plugins.iter().map(|p| p.meta.clone()).collect()
    }

    /// Returns metadata for all installed external plugins (eligible for uninstall).
    pub(crate) fn external_metas(&self) -> Vec<PluginMeta> {
        self.plugins
            .iter()
            .filter(|p| p.meta.external)
            .map(|p| p.meta.clone())
            .collect()
    }

    /// Validates, copies into `plugins/<id>/`, and immediately hot-loads an external plugin.
    pub(crate) fn install_external(
        &mut self,
        manifest_path: &Path,
        now_secs: f64,
        config: &Config,
    ) -> Result<(PluginMeta, PluginEffects), String> {
        let builtin_ids: Vec<&str> = self
            .plugins
            .iter()
            .filter(|p| !p.meta.external)
            .map(|p| p.meta.id)
            .collect();
        let mut plugin = plugin_runtime::install_plugin_from_manifest(
            manifest_path,
            &plugin_runtime::plugins_dir(),
            &builtin_ids,
        )?;
        let meta = plugin.meta();
        let cfg = plugin_config_value(config, meta.id);
        let mut ctx = PluginContext::new(now_secs, 0.0, false, &cfg);
        plugin.init(&mut ctx);
        let effects = ctx
            .take_effects()
            .into_iter()
            .map(|e| (meta.id, e))
            .collect();

        // Replace existing external plugin with the same id if upgrading.
        self.plugins.retain(|p| p.meta.id != meta.id);
        self.plugins.push(RegisteredPlugin {
            meta: meta.clone(),
            instance: Box::new(plugin),
        });
        Ok((meta, effects))
    }

    /// Unloads an external plugin and deletes its `plugins/<id>/` directory.
    pub(crate) fn uninstall_external(&mut self, plugin_id: &str) -> Result<(), String> {
        let Some(pos) = self
            .plugins
            .iter()
            .position(|p| p.meta.id == plugin_id && p.meta.external)
        else {
            return Err("该插件不是可卸载的外部插件".into());
        };
        plugin_runtime::uninstall_external_plugin(plugin_id, &plugin_runtime::plugins_dir())?;
        self.plugins.remove(pos);
        Ok(())
    }

    /// Hot-reloads all external plugins from `plugins/`.
    pub(crate) fn reload_external(
        &mut self,
        now_secs: f64,
        config: &Config,
    ) -> (usize, PluginEffects) {
        self.plugins.retain(|p| !p.meta.external);
        let mut effects = Vec::new();
        let mut count = 0usize;
        for mut ext in plugin_runtime::scan_external_plugins(&plugin_runtime::plugins_dir()) {
            let meta = ext.meta();
            if self.plugins.iter().any(|p| p.meta.id == meta.id) {
                continue;
            }
            let cfg = plugin_config_value(config, meta.id);
            let mut ctx = PluginContext::new(now_secs, 0.0, false, &cfg);
            ext.init(&mut ctx);
            for effect in ctx.take_effects() {
                effects.push((meta.id, effect));
            }
            self.plugins.push(RegisteredPlugin {
                meta,
                instance: Box::new(ext),
            });
            count += 1;
        }
        (count, effects)
    }

    /// Runs `init` once for every registered plugin.
    pub(crate) fn init_all(
        &mut self,
        now_secs: f64,
        config: &Config,
    ) -> PluginEffects {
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
    ) -> (bool, PluginEffects) {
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
    ) -> (bool, PluginEffects) {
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
    use wisland_sdk::UiNode;

    struct DummyPlugin;
    impl IslandPlugin for DummyPlugin {
        fn meta(&self) -> PluginMeta {
            PluginMeta {
                id: "dummy",
                name: "示例".into(),
                glyph: wisland_sdk::Glyphs::BOLT,
                preferred_height: 200.0,
                description: "测试插件".into(),
                version: "0.1.0".into(),
                author: "Test".into(),
                external: false,
            }
        }
        fn view(&self) -> PluginView {
            PluginView::new(UiNode::text("ok"))
        }
    }

    #[test]
    fn plugins_register_and_build_views() {
        let mut mgr = PluginManager::new();
        mgr.register(DummyPlugin);
        let tabs = mgr.tab_infos();
        assert!(tabs.iter().any(|t| t.id == "dummy"));

        let cfg = Config::default();
        let _ = mgr.init_all(0.0, &cfg);
        let view = mgr.build_view(PageKey::Plugin("dummy"));
        assert!(view.is_some());
        assert!(mgr.build_view(PageKey::Home).is_none());
    }
}
