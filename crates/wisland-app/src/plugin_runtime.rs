//! Hot-pluggable external plugin runtime powered by Rhai (`plugins/<id>/`).
//!
//! External plugins consist of a `manifest.json` and a Rhai script (`main.rhai`).
//! They can be installed, reloaded, and uninstalled at runtime from Settings
//! without recompiling or restarting Wisland, and run inside a strict operation
//! budget so a buggy script can never freeze or crash the island.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rhai::{AST, Dynamic, Engine, Map, Scope};
use serde::Deserialize;
use wisland_sdk::{
    IslandPlugin, PluginContext, PluginEffect, PluginEvent, PluginMeta, PluginView, TextAlign,
    TextSize, UiNode, UiTone, intern_plugin_id,
};

const RESERVED_IDS: &[&str] = &[
    "home",
    "msg",
    "stock",
    "weather",
    "ctl",
    "clip",
    "trans",
    "knowledge",
];

#[derive(Debug, Deserialize)]
pub(crate) struct PluginManifest {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) glyph: Option<String>,
    #[serde(default)]
    pub(crate) preferred_height: Option<f32>,
    #[serde(default)]
    pub(crate) description: Option<String>,
    #[serde(default)]
    pub(crate) version: Option<String>,
    #[serde(default)]
    pub(crate) author: Option<String>,
    #[serde(default)]
    pub(crate) entry: Option<String>,
}

/// Returns the default external plugins directory (`<cwd>/plugins`).
pub(crate) fn plugins_dir() -> PathBuf {
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("plugins")
}

pub(crate) fn validate_plugin_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 32 {
        return Err("插件 id 长度须为 1–32 个字符".into());
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err("插件 id 只能包含小写字母、数字、- 和 _".into());
    }
    if RESERVED_IDS.contains(&id) {
        return Err(format!("插件 id \"{id}\" 与内置页面冲突"));
    }
    Ok(())
}

/// A sandboxed Rhai script plugin implementing [`IslandPlugin`].
pub(crate) struct RhaiPlugin {
    meta: PluginMeta,
    engine: Engine,
    ast: AST,
    state: Dynamic,
    effects_buf: Arc<Mutex<Vec<PluginEffect>>>,
    cached_view: PluginView,
    has_init: bool,
    has_tick: bool,
    has_on_event: bool,
}

impl RhaiPlugin {
    pub(crate) fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let manifest_path = dir.join("manifest.json");
        let raw_manifest = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("无法读取 {}: {e}", manifest_path.display()))?;
        let manifest: PluginManifest = serde_json::from_str(&raw_manifest)
            .map_err(|e| format!("manifest.json 格式错误: {e}"))?;

        validate_plugin_id(manifest.id.trim())?;
        let name = manifest.name.trim();
        if name.is_empty() {
            return Err("manifest.json 缺少 name 字段".into());
        }

        let entry_name = manifest.entry.as_deref().unwrap_or("main.rhai").trim();
        if entry_name.is_empty()
            || entry_name.contains("..")
            || entry_name.contains('/')
            || entry_name.contains('\\')
        {
            return Err("manifest.json 的 entry 必须是同目录下的脚本文件名".into());
        }
        let script_path = dir.join(entry_name);
        let script = std::fs::read_to_string(&script_path)
            .map_err(|e| format!("无法读取脚本 {}: {e}", script_path.display()))?;

        let glyph = manifest
            .glyph
            .as_deref()
            .and_then(|s| s.chars().next())
            .unwrap_or(wisland_sdk::Glyphs::BOLT);
        let preferred_height = manifest
            .preferred_height
            .unwrap_or(240.0)
            .clamp(140.0, 420.0);

        let meta = PluginMeta {
            id: intern_plugin_id(manifest.id.trim()),
            name: name.to_owned(),
            glyph,
            preferred_height,
            description: manifest
                .description
                .unwrap_or_else(|| "外部 Rhai 插件".into()),
            version: manifest.version.unwrap_or_else(|| "0.1.0".into()),
            author: manifest.author.unwrap_or_else(|| "Community".into()),
            external: true,
        };

        let effects_buf = Arc::new(Mutex::new(Vec::new()));
        let engine = build_engine(Arc::clone(&effects_buf));
        let ast = engine
            .compile(&script)
            .map_err(|e| format!("脚本编译失败 ({}): {e}", script_path.display()))?;

        let mut has_init = false;
        let mut has_tick = false;
        let mut has_on_event = false;
        let mut has_view = false;
        for f in ast.iter_functions() {
            match f.name {
                "init" => has_init = true,
                "tick" => has_tick = true,
                "on_event" => has_on_event = true,
                "view" => has_view = true,
                _ => {}
            }
        }
        if !has_view {
            return Err("插件脚本必须定义 fn view(state) 函数".into());
        }

        let mut plugin = Self {
            meta,
            engine,
            ast,
            state: Dynamic::from(Map::new()),
            effects_buf,
            cached_view: error_view("正在初始化插件…"),
            has_init,
            has_tick,
            has_on_event,
        };
        plugin.rebuild_view();
        Ok(plugin)
    }

    fn drain_effects(&self, ctx: &mut PluginContext<'_>) {
        if let Ok(mut buf) = self.effects_buf.lock() {
            for effect in buf.drain(..) {
                ctx.emit(effect);
            }
        }
    }

    fn rebuild_view(&mut self) {
        let mut scope = Scope::new();
        match self
            .engine
            .call_fn::<Dynamic>(&mut scope, &self.ast, "view", (self.state.clone(),))
        {
            Ok(val) => {
                self.cached_view = parse_plugin_view(&val, self.meta.preferred_height)
                    .unwrap_or_else(|e| error_view(&format!("界面描述错误：{e}")));
            }
            Err(err) => {
                self.cached_view = error_view(&format!("view() 运行错误：{err}"));
            }
        }
        // Building a view is not a user action. Do not defer playback to another callback.
        if let Ok(mut effects) = self.effects_buf.lock() {
            effects.retain(|effect| !matches!(effect, PluginEffect::Audio(_)));
        }
    }
}

// serde_json's arbitrary_precision feature serializes numbers as special maps.
// Convert JSON values directly so persisted slider values and counters remain numeric.
fn config_dynamic(value: &serde_json::Value) -> Dynamic {
    use serde_json::Value;
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(b) => (*b).into(),
        Value::String(s) => s.clone().into(),
        Value::Number(n) => n
            .as_i64()
            .map(Dynamic::from)
            .or_else(|| n.as_f64().map(Dynamic::from))
            .unwrap_or(Dynamic::UNIT),
        Value::Array(a) => Dynamic::from_array(a.iter().map(config_dynamic).collect()),
        Value::Object(m) => Dynamic::from_map(
            m.iter()
                .map(|(key, item)| (key.clone().into(), config_dynamic(item)))
                .collect(),
        ),
    }
}

impl IslandPlugin for RhaiPlugin {
    fn meta(&self) -> PluginMeta {
        self.meta.clone()
    }

    fn init(&mut self, ctx: &mut PluginContext<'_>) {
        if self.has_init {
            let cfg_dyn = config_dynamic(ctx.config);
            let mut scope = Scope::new();
            match self.engine.call_fn::<Dynamic>(
                &mut scope,
                &self.ast,
                "init",
                (self.state.clone(), cfg_dyn),
            ) {
                Ok(next) => self.state = next,
                Err(err) => {
                    tracing::warn!(plugin = self.meta.id, %err, "rhai plugin init failed");
                }
            }
            self.drain_effects(ctx);
        }
        self.rebuild_view();
    }

    fn tick(&mut self, ctx: &mut PluginContext<'_>) -> bool {
        if !self.has_tick {
            return false;
        }
        let mut scope = Scope::new();
        let res = self.engine.call_fn::<Dynamic>(
            &mut scope,
            &self.ast,
            "tick",
            (self.state.clone(), ctx.dt as f64, ctx.now_secs),
        );
        self.drain_effects(ctx);
        match res {
            Ok(val) => {
                if let Some(map) = val.try_cast::<Map>() {
                    if let Some(next_state) = map.get("state") {
                        self.state = next_state.clone();
                    }
                    let dirty = map
                        .get("dirty")
                        .and_then(|v| v.as_bool().ok())
                        .unwrap_or(false);
                    if dirty {
                        self.rebuild_view();
                    }
                    dirty
                } else {
                    false
                }
            }
            Err(err) => {
                tracing::warn!(plugin = self.meta.id, %err, "rhai plugin tick failed");
                false
            }
        }
    }

    fn on_event(&mut self, event: PluginEvent, ctx: &mut PluginContext<'_>) -> bool {
        if !self.has_on_event {
            return false;
        }
        let mut ev_map = Map::new();
        match event {
            PluginEvent::Click { id } => {
                ev_map.insert("type".into(), Dynamic::from("click"));
                ev_map.insert("id".into(), Dynamic::from(id));
            }
            PluginEvent::SliderChange { id, value } => {
                ev_map.insert("type".into(), Dynamic::from("slider"));
                ev_map.insert("id".into(), Dynamic::from(id));
                ev_map.insert("value".into(), Dynamic::from(value as f64));
            }
            PluginEvent::Scroll { delta } => {
                ev_map.insert("type".into(), Dynamic::from("scroll"));
                ev_map.insert("delta".into(), Dynamic::from(delta as f64));
            }
            PluginEvent::AudioEnded { ok } => {
                ev_map.insert("type".into(), Dynamic::from("audio_end"));
                ev_map.insert("ok".into(), Dynamic::from(ok));
            }
            PluginEvent::Activate => {
                ev_map.insert("type".into(), Dynamic::from("activate"));
            }
            PluginEvent::Deactivate => {
                ev_map.insert("type".into(), Dynamic::from("deactivate"));
            }
        }
        let mut scope = Scope::new();
        let res = self.engine.call_fn::<Dynamic>(
            &mut scope,
            &self.ast,
            "on_event",
            (self.state.clone(), Dynamic::from(ev_map)),
        );
        self.drain_effects(ctx);
        match res {
            Ok(next) => {
                self.state = next;
                self.rebuild_view();
                true
            }
            Err(err) => {
                tracing::warn!(plugin = self.meta.id, %err, "rhai plugin on_event failed");
                self.cached_view = error_view(&format!("事件运行错误：{err}"));
                true
            }
        }
    }

    fn view(&self) -> PluginView {
        self.cached_view.clone()
    }
}

/// Scans `dir` for external plugin subdirectories containing `manifest.json`.
pub(crate) fn scan_external_plugins(dir: &Path) -> Vec<RhaiPlugin> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("manifest.json").is_file())
        .collect();
    dirs.sort();
    let mut out = Vec::new();
    for path in dirs {
        match RhaiPlugin::load_from_dir(&path) {
            Ok(plugin) => {
                tracing::info!(plugin = plugin.meta.id, "loaded external plugin");
                out.push(plugin);
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), %err, "skipped invalid external plugin");
            }
        }
    }
    out
}

/// Validates a plugin from `manifest_path`, copies its folder into `target_root/<id>/`,
/// and returns the hot-loaded [`RhaiPlugin`].
pub(crate) fn install_plugin_from_manifest(
    manifest_path: &Path,
    target_root: &Path,
    builtin_ids: &[&str],
) -> Result<RhaiPlugin, String> {
    let src_dir = manifest_path.parent().ok_or("无效的 manifest.json 路径")?;
    // Dry-run compile & validate before copying anything.
    let validated = RhaiPlugin::load_from_dir(src_dir)?;
    let id = validated.meta.id;
    if builtin_ids.contains(&id) {
        return Err(format!(
            "插件 id \"{id}\" 与内置插件冲突，请修改 manifest.json 中的 id"
        ));
    }

    std::fs::create_dir_all(target_root).map_err(|e| format!("无法创建 plugins 目录: {e}"))?;
    let dest_dir = target_root.join(id);

    // If installing from a different folder than dest_dir, copy cleanly.
    let same_dir = src_dir.canonicalize().ok() == dest_dir.canonicalize().ok();
    if !same_dir {
        if dest_dir.exists() {
            std::fs::remove_dir_all(&dest_dir)
                .map_err(|e| format!("无法覆盖旧版本插件目录: {e}"))?;
        }
        copy_dir_flat(src_dir, &dest_dir)?;
    }
    RhaiPlugin::load_from_dir(&dest_dir)
}

/// Removes an installed external plugin folder from `target_root/<plugin_id>/`.
pub(crate) fn uninstall_external_plugin(plugin_id: &str, target_root: &Path) -> Result<(), String> {
    validate_plugin_id(plugin_id)?;
    let dir = target_root.join(plugin_id);
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("删除插件目录失败: {e}"))?;
    }
    Ok(())
}

fn copy_dir_flat(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("创建目录失败: {e}"))?;
    let entries = std::fs::read_dir(src).map_err(|e| format!("读取插件目录失败: {e}"))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && let Some(name) = p.file_name()
        {
            std::fs::copy(&p, dst.join(name))
                .map_err(|e| format!("复制文件 {} 失败: {e}", p.display()))?;
        }
    }
    Ok(())
}

fn error_view(msg: &str) -> PluginView {
    PluginView::new(UiNode::titled_card(
        "插件运行异常",
        Some(msg.to_owned()),
        UiNode::caption("请检查插件脚本并点击设置中的「重新加载外部插件」。"),
    ))
    .with_height(180.0)
}

fn build_engine(effects_buf: Arc<Mutex<Vec<PluginEffect>>>) -> Engine {
    let mut engine = Engine::new();
    engine.set_max_operations(50_000);
    engine.set_max_call_levels(32);
    engine.set_max_string_size(32 * 1024);
    engine.set_max_array_size(512);
    engine.set_max_map_size(256);

    let audio_effects = Arc::clone(&effects_buf);
    crate::audio::register(&mut engine, move |request| {
        if let Ok(mut buffer) = audio_effects.lock() {
            // Each callback needs only its last volume and playback commands.
            let volume = matches!(request, wisland_sdk::AudioRequest::Volume(_));
            buffer.retain(|e| {
                !matches!(e, PluginEffect::Audio(r)
                if matches!(r, wisland_sdk::AudioRequest::Volume(_)) == volume)
            });
            buffer.push(PluginEffect::Audio(request));
        }
    });

    // Host side-effect functions
    let eff = Arc::clone(&effects_buf);
    engine.register_fn(
        "notify_banner",
        move |title: &str, detail: &str, duration_ms: i64| {
            if let Ok(mut b) = eff.lock() {
                b.push(PluginEffect::NotifyBanner {
                    title: title.to_owned(),
                    detail: detail.to_owned(),
                    duration_ms: duration_ms.clamp(800, 15_000) as u64,
                });
            }
        },
    );
    let eff = Arc::clone(&effects_buf);
    engine.register_fn("desktop_popup", move |title: &str, body: &str| {
        if let Ok(mut b) = eff.lock() {
            b.push(PluginEffect::DesktopPopup {
                title: title.to_owned(),
                body: body.to_owned(),
            });
        }
    });
    let eff = Arc::clone(&effects_buf);
    engine.register_fn("copy_to_clipboard", move |text: &str| {
        if let Ok(mut b) = eff.lock() {
            b.push(PluginEffect::CopyToClipboard(text.to_owned()));
        }
    });
    let eff = Arc::clone(&effects_buf);
    engine.register_fn("open_url", move |url: &str| {
        if let Ok(mut b) = eff.lock() {
            b.push(PluginEffect::OpenUrl(url.to_owned()));
        }
    });
    let eff = Arc::clone(&effects_buf);
    engine.register_fn("save_config", move |val: Dynamic| {
        if let Ok(json) = rhai::serde::from_dynamic::<serde_json::Value>(&val)
            && let Ok(mut b) = eff.lock()
        {
            b.push(PluginEffect::SaveConfig(json));
        }
    });

    // Ergonomic UI builders (matching wisland-sdk::UiNode)
    engine.register_fn("column", |gap: i64, children: rhai::Array| {
        let mut m = Map::new();
        m.insert("type".into(), "column".into());
        m.insert("gap".into(), (gap as f64).into());
        m.insert("children".into(), children.into());
        m
    });
    engine.register_fn("row", |gap: i64, children: rhai::Array| {
        let mut m = Map::new();
        m.insert("type".into(), "row".into());
        m.insert("gap".into(), (gap as f64).into());
        m.insert("children".into(), children.into());
        m
    });
    engine.register_fn("card", |child: Map| {
        let mut m = Map::new();
        m.insert("type".into(), "card".into());
        m.insert("child".into(), child.into());
        m
    });
    engine.register_fn("titled_card", |title: &str, subtitle: &str, child: Map| {
        let mut m = Map::new();
        m.insert("type".into(), "card".into());
        m.insert("title".into(), title.into());
        if !subtitle.is_empty() {
            m.insert("subtitle".into(), subtitle.into());
        }
        m.insert("child".into(), child.into());
        m
    });
    engine.register_fn("display_text", |text: &str| {
        let mut m = Map::new();
        m.insert("type".into(), "text".into());
        m.insert("size".into(), "display".into());
        m.insert("align".into(), "center".into());
        m.insert("text".into(), text.into());
        m
    });
    engine.register_fn("title", |text: &str| {
        let mut m = Map::new();
        m.insert("type".into(), "text".into());
        m.insert("size".into(), "title".into());
        m.insert("text".into(), text.into());
        m
    });
    engine.register_fn("text", |text: &str| {
        let mut m = Map::new();
        m.insert("type".into(), "text".into());
        m.insert("size".into(), "body".into());
        m.insert("text".into(), text.into());
        m
    });
    engine.register_fn("caption", |text: &str| {
        let mut m = Map::new();
        m.insert("type".into(), "text".into());
        m.insert("size".into(), "caption".into());
        m.insert("tone".into(), "muted".into());
        m.insert("text".into(), text.into());
        m
    });
    engine.register_fn("badge", |text: &str, tone: &str| {
        let mut m = Map::new();
        m.insert("type".into(), "badge".into());
        m.insert("text".into(), text.into());
        m.insert("tone".into(), tone.into());
        m
    });
    engine.register_fn("button", |id: &str, label: &str| {
        let mut m = Map::new();
        m.insert("type".into(), "button".into());
        m.insert("id".into(), id.into());
        m.insert("label".into(), label.into());
        m.insert("active".into(), false.into());
        m
    });
    engine.register_fn("accent_button", |id: &str, label: &str| {
        let mut m = Map::new();
        m.insert("type".into(), "button".into());
        m.insert("id".into(), id.into());
        m.insert("label".into(), label.into());
        m.insert("tone".into(), "accent".into());
        m.insert("active".into(), true.into());
        m
    });
    engine.register_fn("toggle", |id: &str, label: &str, checked: bool| {
        let mut m = Map::new();
        m.insert("type".into(), "toggle".into());
        m.insert("id".into(), id.into());
        m.insert("label".into(), label.into());
        m.insert("checked".into(), checked.into());
        m
    });
    engine.register_fn("progress", |value: f64, tone: &str| {
        let mut m = Map::new();
        m.insert("type".into(), "progress".into());
        m.insert("value".into(), value.into());
        m.insert("tone".into(), tone.into());
        m
    });
    engine.register_fn(
        "slider",
        |id: &str, label: &str, value: f64, display: &str| {
            let mut m = Map::new();
            m.insert("type".into(), "slider".into());
            m.insert("id".into(), id.into());
            m.insert("label".into(), label.into());
            m.insert("value".into(), value.into());
            m.insert("display".into(), display.into());
            m
        },
    );
    engine.register_fn("divider", || {
        let mut m = Map::new();
        m.insert("type".into(), "divider".into());
        m
    });
    engine.register_fn("space", |size: i64| {
        let mut m = Map::new();
        m.insert("type".into(), "space".into());
        m.insert("size".into(), (size as f64).into());
        m
    });

    engine
}

fn parse_tone(s: Option<&str>) -> UiTone {
    match s.unwrap_or("neutral") {
        "accent" => UiTone::Accent,
        "success" => UiTone::Success,
        "warning" => UiTone::Warning,
        "danger" => UiTone::Danger,
        "muted" => UiTone::Muted,
        _ => UiTone::Neutral,
    }
}

fn dyn_f32(map: &Map, key: &str, default: f32) -> f32 {
    map.get(key)
        .and_then(|v| {
            v.as_float()
                .ok()
                .map(|f| f as f32)
                .or_else(|| v.as_int().ok().map(|i| i as f32))
        })
        .unwrap_or(default)
}

fn dyn_str(map: &Map, key: &str) -> Option<String> {
    map.get(key).and_then(|v| v.clone().into_string().ok())
}

fn parse_plugin_view(val: &Dynamic, default_h: f32) -> Result<PluginView, String> {
    let map = val.clone().try_cast::<Map>().ok_or("view() 必须返回 Map")?;
    if let Some(root_val) = map.get("root") {
        let root = parse_ui_node(root_val)?;
        let h = dyn_f32(&map, "height", default_h);
        Ok(PluginView::new(root).with_height(h))
    } else {
        let root = parse_ui_node(val)?;
        Ok(PluginView::new(root).with_height(default_h))
    }
}

fn parse_ui_node(val: &Dynamic) -> Result<UiNode, String> {
    let map = val.clone().try_cast::<Map>().ok_or("UI 节点必须是 Map")?;
    let kind = dyn_str(&map, "type").ok_or("UI 节点缺少 type 字段")?;
    match kind.as_str() {
        "column" => {
            let gap = dyn_f32(&map, "gap", 8.0);
            let padding = dyn_f32(&map, "padding", 0.0);
            let children = parse_children(&map)?;
            Ok(UiNode::Column {
                gap,
                padding,
                children,
            })
        }
        "row" => {
            let gap = dyn_f32(&map, "gap", 8.0);
            let padding = dyn_f32(&map, "padding", 0.0);
            let children = parse_children(&map)?;
            Ok(UiNode::Row {
                gap,
                padding,
                children,
            })
        }
        "card" => {
            let title = dyn_str(&map, "title");
            let subtitle = dyn_str(&map, "subtitle");
            let tone = parse_tone(dyn_str(&map, "tone").as_deref());
            let padding = dyn_f32(&map, "padding", 12.0);
            let child = map
                .get("child")
                .map(parse_ui_node)
                .transpose()?
                .unwrap_or_else(|| UiNode::space(0.0));
            Ok(UiNode::Card {
                title,
                subtitle,
                tone,
                padding,
                child: Box::new(child),
            })
        }
        "text" => {
            let text = dyn_str(&map, "text").unwrap_or_default();
            let size = match dyn_str(&map, "size").as_deref() {
                Some("display") => TextSize::Display,
                Some("title") => TextSize::Title,
                Some("caption") => TextSize::Caption,
                _ => TextSize::Body,
            };
            let align = match dyn_str(&map, "align").as_deref() {
                Some("center") => TextAlign::Center,
                Some("end") => TextAlign::End,
                _ => TextAlign::Start,
            };
            let tone = parse_tone(dyn_str(&map, "tone").as_deref());
            Ok(UiNode::Text {
                text,
                size,
                tone,
                align,
            })
        }
        "badge" => Ok(UiNode::Badge {
            text: dyn_str(&map, "text").unwrap_or_default(),
            tone: parse_tone(dyn_str(&map, "tone").as_deref()),
        }),
        "button" => Ok(UiNode::Button {
            id: dyn_str(&map, "id").unwrap_or_default(),
            label: dyn_str(&map, "label").unwrap_or_default(),
            glyph: dyn_str(&map, "glyph").and_then(|s| s.chars().next()),
            tone: parse_tone(dyn_str(&map, "tone").as_deref()),
            active: map
                .get("active")
                .and_then(|v| v.as_bool().ok())
                .unwrap_or(false),
            disabled: map
                .get("disabled")
                .and_then(|v| v.as_bool().ok())
                .unwrap_or(false),
        }),
        "toggle" => Ok(UiNode::Toggle {
            id: dyn_str(&map, "id").unwrap_or_default(),
            label: dyn_str(&map, "label").unwrap_or_default(),
            description: dyn_str(&map, "description"),
            checked: map
                .get("checked")
                .and_then(|v| v.as_bool().ok())
                .unwrap_or(false),
        }),
        "progress" => Ok(UiNode::Progress {
            value: dyn_f32(&map, "value", 0.0).clamp(0.0, 1.0),
            label: dyn_str(&map, "label"),
            tone: parse_tone(dyn_str(&map, "tone").as_deref()),
        }),
        "slider" => Ok(UiNode::Slider {
            id: dyn_str(&map, "id").unwrap_or_default(),
            label: dyn_str(&map, "label").unwrap_or_default(),
            value: dyn_f32(&map, "value", 0.0).clamp(0.0, 1.0),
            display: dyn_str(&map, "display"),
        }),
        "divider" => Ok(UiNode::Divider),
        "spacer" => Ok(UiNode::Spacer {
            flex: dyn_f32(&map, "flex", 1.0),
        }),
        "space" => Ok(UiNode::FixedSpace {
            size: dyn_f32(&map, "size", 8.0),
        }),
        other => Err(format!("未知 UI 节点类型: {other}")),
    }
}

fn parse_children(map: &Map) -> Result<Vec<UiNode>, String> {
    let Some(arr) = map
        .get("children")
        .and_then(|v| v.clone().try_cast::<rhai::Array>())
    else {
        return Ok(Vec::new());
    };
    arr.iter().map(parse_ui_node).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_api_uses_scoped_effects_and_numeric_config() {
        use wisland_sdk::AudioRequest;
        let effects = Arc::new(Mutex::new(Vec::new()));
        let engine = build_engine(effects.clone());
        let config = config_dynamic(&serde_json::json!({"gain":0.4,"notes":[60,64,67]}));
        let mut scope = Scope::new();
        scope.push_dynamic("cfg", config);
        engine
            .run_with_scope(
                &mut scope,
                r#"
            set_volume(cfg.gain);
            play_note(60, 500);
            play_sequence([69, cfg.notes], 420, 110, "soft");
        "#,
            )
            .unwrap();
        assert_eq!(
            *effects.lock().unwrap(),
            vec![
                PluginEffect::Audio(AudioRequest::Volume(0.4)),
                PluginEffect::Audio(AudioRequest::Sequence {
                    steps: vec![vec![69], vec![60, 64, 67]],
                    duration_ms: 420,
                    gap_ms: 110,
                    timbre: "soft".into()
                })
            ]
        );
        engine.run(r#"play_chord([60,64,67],400);play_audio("alert.wav");play_sound("click");stop_audio();"#).unwrap();
        assert_eq!(
            effects.lock().unwrap().last(),
            Some(&PluginEffect::Audio(AudioRequest::Stop))
        );
    }

    #[test]
    fn install_run_and_uninstall_rhai_plugin_end_to_end() {
        let tmp = std::env::temp_dir().join(format!("wisland-rhai-test-{}", std::process::id()));
        let src = tmp.join("src");
        let root = tmp.join("plugins");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&src).unwrap();

        std::fs::write(
            src.join("manifest.json"),
            r#"{
                "id": "demo_counter",
                "name": "计数",
                "version": "1.0.0",
                "author": "Test"
            }"#,
        )
        .unwrap();
        std::fs::write(
            src.join("main.rhai"),
            r#"
            fn init(state, config) {
                state.count = 0;
                state
            }
            fn on_event(state, ev) {
                if ev.type == "click" && ev.id == "inc" {
                    state.count += 1;
                    notify_banner("计数+1", "当前: " + state.count, 2000);
                }
                state
            }
            fn view(state) {
                #{
                    height: 200,
                    root: titled_card("测试计数", "当前: " + state.count, accent_button("inc", "+1"))
                }
            }
            "#,
        )
        .unwrap();

        let mut plugin =
            install_plugin_from_manifest(&src.join("manifest.json"), &root, &["habit"]).unwrap();
        assert_eq!(plugin.meta().id, "demo_counter");
        assert!(plugin.meta().external);

        let cfg = serde_json::Value::Null;
        let mut init_ctx = PluginContext::new(0.0, 0.0, false, &cfg);
        plugin.init(&mut init_ctx);

        let mut click_ctx = PluginContext::new(1.0, 0.016, true, &cfg);
        assert!(plugin.on_event(PluginEvent::Click { id: "inc".into() }, &mut click_ctx));
        assert!(
            click_ctx
                .take_effects()
                .iter()
                .any(|e| matches!(e, PluginEffect::NotifyBanner { .. }))
        );

        uninstall_external_plugin("demo_counter", &root).unwrap();
        assert!(!root.join("demo_counter").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
