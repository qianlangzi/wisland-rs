//! Core trait, metadata, events, and host effects for Wisland plugins.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use crate::ui::PluginView;

/// Interns a dynamic plugin identifier into a `'static` string slice so
/// `PageKey::Plugin(&'static str)` remains `Copy` across the renderer and host.
pub fn intern_plugin_id(id: &str) -> &'static str {
    static TABLE: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut guard = TABLE
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .expect("plugin id interner poisoned");
    if let Some(&existing) = guard.get(id) {
        return existing;
    }
    let leaked: &'static str = Box::leak(id.to_owned().into_boxed_str());
    guard.insert(leaked);
    leaked
}

/// Metadata describing a registered Wisland plugin (built-in or external).
#[derive(Clone, Debug, PartialEq)]
pub struct PluginMeta {
    /// Unique stable identifier (lowercase ASCII, e.g. `"habit"`).
    /// Used for tab persistence (`tab_order`) and plugin config (`plugins.<id>`).
    pub id: &'static str,
    /// Display label shown inside the active navigation pill.
    pub name: String,
    /// Icon glyph shown in the navigation bar (e.g. from `Glyphs` or Segoe Fluent Icons).
    pub glyph: char,
    /// Default expanded page height in logical pixels (typically `200.0..=400.0`).
    pub preferred_height: f32,
    /// Short one-line description shown in Settings / plugin list.
    pub description: String,
    /// Semantic version string (e.g. `"0.1.0"`).
    pub version: String,
    /// Author name or handle.
    pub author: String,
    /// `true` for hot-loaded external plugins installed under `plugins/` (can be uninstalled).
    pub external: bool,
}

/// Compact summary passed to the renderer so it can draw plugin tabs in the nav bar
/// without knowing plugin internals.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginTabInfo {
    pub id: &'static str,
    pub label: String,
    pub glyph: char,
    pub preferred_height: f32,
}

impl From<&PluginMeta> for PluginTabInfo {
    fn from(meta: &PluginMeta) -> Self {
        Self {
            id: meta.id,
            label: meta.name.clone(),
            glyph: meta.glyph,
            preferred_height: meta.preferred_height,
        }
    }
}

impl From<PluginMeta> for PluginTabInfo {
    fn from(meta: PluginMeta) -> Self {
        Self {
            id: meta.id,
            label: meta.name,
            glyph: meta.glyph,
            preferred_height: meta.preferred_height,
        }
    }
}

/// User interaction or lifecycle event delivered to a plugin.
#[derive(Clone, Debug, PartialEq)]
pub enum PluginEvent {
    /// Current playback completed, or failed to start. Cancelled clips produce no event.
    AudioEnded { ok: bool },
    /// User clicked a [`crate::UiNode::Button`] or [`crate::UiNode::Toggle`].
    Click { id: String },
    /// User clicked or dragged a [`crate::UiNode::Slider`] (`value` in `0.0..=1.0`).
    SliderChange { id: String, value: f32 },
    /// User scrolled the mouse wheel while this plugin tab is active.
    Scroll { delta: f32 },
    /// This plugin's tab became the active visible page.
    Activate,
    /// User switched away from this plugin's tab or collapsed the island.
    Deactivate,
}

/// Audio requests are scoped to the visible plugin, with durations in milliseconds.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioRequest {
    Sound(String),
    File(String),
    Sequence {
        steps: Vec<Vec<u8>>,
        duration_ms: u32,
        gap_ms: u32,
        timbre: String,
    },
    Volume(f32),
    Stop,
}

/// Side-effect a plugin can request from the Wisland host without touching Win32 or the island body.
#[derive(Clone, Debug, PartialEq)]
pub enum PluginEffect {
    Audio(AudioRequest),
    /// Show an activity banner in the compact island (with subtle breathing glow).
    NotifyBanner {
        title: String,
        detail: String,
        duration_ms: u64,
    },
    /// Show a native Wisland desktop toast popup.
    DesktopPopup {
        title: String,
        body: String,
    },
    /// Copy plain text into the Windows clipboard.
    CopyToClipboard(String),
    /// Open a web URL in the user's default browser.
    OpenUrl(String),
    /// Persist plugin-scoped JSON config under `plugins.<id>` in `config.json`.
    SaveConfig(serde_json::Value),
}

/// Execution context passed to plugin lifecycle and event hooks.
pub struct PluginContext<'a> {
    /// Monotonic elapsed seconds since Wisland started.
    pub now_secs: f64,
    /// Delta time in seconds since the last frame tick (for stepping [`crate::AnimatedValue`]).
    pub dt: f32,
    /// `true` when the island is expanded and this plugin's tab is currently visible.
    pub is_active: bool,
    /// Plugin-scoped config value from `config.json` (`plugins.<id>`), or `Value::Null`.
    pub config: &'a serde_json::Value,
    effects: Vec<PluginEffect>,
}

impl<'a> PluginContext<'a> {
    pub fn new(now_secs: f64, dt: f32, is_active: bool, config: &'a serde_json::Value) -> Self {
        Self {
            now_secs,
            dt,
            is_active,
            config,
            effects: Vec::new(),
        }
    }

    /// Enqueue a raw [`PluginEffect`].
    pub fn emit(&mut self, effect: PluginEffect) {
        self.effects.push(effect);
    }

    /// Show a compact island banner notification for `duration_ms` milliseconds.
    pub fn notify_banner(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        duration_ms: u64,
    ) {
        self.emit(PluginEffect::NotifyBanner {
            title: title.into(),
            detail: detail.into(),
            duration_ms,
        });
    }

    /// Show a Wisland desktop popup toast.
    pub fn desktop_popup(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.emit(PluginEffect::DesktopPopup {
            title: title.into(),
            body: body.into(),
        });
    }

    /// Copy text to the Windows clipboard.
    pub fn copy_to_clipboard(&mut self, text: impl Into<String>) {
        self.emit(PluginEffect::CopyToClipboard(text.into()));
    }

    /// Open a URL in the default browser.
    pub fn open_url(&mut self, url: impl Into<String>) {
        self.emit(PluginEffect::OpenUrl(url.into()));
    }

    /// Save plugin-scoped configuration JSON to `config.json` under `plugins.<id>`.
    pub fn save_config(&mut self, value: serde_json::Value) {
        self.emit(PluginEffect::SaveConfig(value));
    }

    /// Drain all effects emitted during this hook call (called by the host).
    pub fn take_effects(self) -> Vec<PluginEffect> {
        self.effects
    }
}

/// Core trait implemented by every Wisland feature plugin.
///
/// Plugins cannot mutate Wisland's island geometry, window management, or
/// DirectComposition internals. Instead, they declare UI with [`PluginView`]
/// and request host actions through [`PluginContext`].
pub trait IslandPlugin: Send {
    /// Returns static metadata for this plugin.
    fn meta(&self) -> PluginMeta;

    /// Called once when the plugin is loaded at startup.
    fn init(&mut self, _ctx: &mut PluginContext<'_>) {}

    /// Called on frame ticks to advance animations or timers.
    ///
    /// Return `true` **only** when visual state changed and needs a repaint,
    /// so idle plugins consume zero extra GPU/CPU frames.
    fn tick(&mut self, _ctx: &mut PluginContext<'_>) -> bool {
        false
    }

    /// Called when the user interacts with the plugin's UI or switches to/from its tab.
    ///
    /// Return `true` if the plugin's view should be rebuilt and repainted.
    fn on_event(&mut self, _event: PluginEvent, _ctx: &mut PluginContext<'_>) -> bool {
        false
    }

    /// Builds the current declarative UI tree for this plugin's expanded page.
    fn view(&self) -> PluginView;
}
