use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::shape::Edge;
use crate::theme::{MotionMode, Palette, Rgba, ThemeMode};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config I/O: {0}")]
    Io(#[from] io::Error),
    #[error("config JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config(Value);

impl Default for Config {
    fn default() -> Self {
        Self::default_config()
    }
}

impl Config {
    pub fn default_config() -> Self {
        Self(
            serde_json::from_str(include_str!("../../../config.example.json"))
                .expect("embedded config.example.json must be valid JSON"),
        )
    }

    pub fn load_or_default(path: &Path) -> Self {
        Self::read(path).unwrap_or_default()
    }

    pub fn read(path: &Path) -> Result<Self, ConfigError> {
        let value = Self::read_object(path)?;
        let mut config = Self::default_config();
        // Older installations disabled both network lookups with one switch.
        if value.pointer("/media/lyrics") == Some(&Value::Bool(false))
            && value.pointer("/media/online_details").is_none()
        {
            config.set("media.online_details", Value::Bool(false));
        }
        // Missing keys only have meaning before the defaults are merged. Never
        // infer a network mode from stale credentials after an explicit choice.
        if let Some(old) = value.get("knowledge").filter(|k| k.is_object())
            && old.get("mode").is_none()
        {
            let configured = |key: &str| old[key].as_str().is_some_and(|s| !s.trim().is_empty());
            let mode = if old["ssh_enabled"] == true {
                "ssh"
            } else if configured("server_url") {
                "server"
            } else {
                "local_only"
            };
            config.set("knowledge.mode", mode.into());
            if mode == "ssh" {
                config.set("knowledge.ssh_remote_port", 8766.into());
            }
            if configured("vault") || mode != "local_only" {
                config.set("knowledge.layout", "para".into());
                config.set("knowledge.profile", "para".into());
            }
            // Before local archiving existed a disconnected installation only
            // collected sources. Do not publish its backlog on upgrade.
            if mode == "local_only" && configured("vault") {
                config.set("knowledge.local_archive", false.into());
            }
        }
        merge(&mut config.0, value);
        Ok(config)
    }

    fn read_object(path: &Path) -> Result<Value, ConfigError> {
        let bytes = fs::read(path)?;
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        let value: Value = serde_json::from_slice(bytes)?;
        if !value.is_object() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "配置须为 JSON 对象").into());
        }
        Ok(value)
    }

    /// Applies only the values edited since the form was opened.
    pub fn with_edits(&self, baseline: &Self, edited: &Self) -> Self {
        fn apply(live: &mut Value, baseline: Option<&Value>, edited: &Value) {
            if baseline == Some(edited) {
                return;
            }
            match (
                baseline.and_then(Value::as_object),
                edited.as_object(),
                live.as_object_mut(),
            ) {
                (Some(original), Some(form), Some(current)) => {
                    for (key, value) in form {
                        if original.get(key) != Some(value) {
                            apply(
                                current.entry(key).or_insert(Value::Null),
                                original.get(key),
                                value,
                            );
                        }
                    }
                }
                _ => *live = edited.clone(),
            }
        }
        let mut current = self.clone();
        apply(&mut current.0, Some(&baseline.0), &edited.0);
        current
    }

    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        // Never replace an unreadable file with defaults, including when an
        // external editor temporarily leaves the file in an invalid state.
        match Self::read_object(path) {
            Ok(_) => {}
            Err(ConfigError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        write_json_atomic(path, &self.0)
    }

    /// Explicitly overwrites the target file (used for user-confirmed reset or import).
    pub fn replace_file(&self, path: &Path) -> Result<(), ConfigError> {
        write_json_atomic(path, &self.0)
    }

    pub fn raw(&self) -> &Value {
        &self.0
    }

    pub fn get(&self, path: &str) -> Option<&Value> {
        path.split('.').try_fold(&self.0, |node, key| node.get(key))
    }

    pub fn get_str(&self, path: &str) -> Option<&str> {
        self.get(path)?.as_str()
    }
    pub fn get_f64(&self, path: &str) -> Option<f64> {
        self.get(path)?.as_f64()
    }
    pub fn get_bool(&self, path: &str) -> Option<bool> {
        self.get(path)?.as_bool()
    }
    pub fn get_u64(&self, path: &str) -> Option<u64> {
        self.get(path)?.as_u64()
    }

    pub fn set(&mut self, path: &str, value: Value) {
        let mut node = &mut self.0;
        for key in path.split('.') {
            if !node.is_object() {
                *node = Value::Object(Default::default());
            }
            node = node
                .as_object_mut()
                .unwrap()
                .entry(key)
                .or_insert(Value::Null);
        }
        *node = value;
    }

    pub fn island(&self) -> IslandConfig {
        IslandConfig::from(self)
    }
}

pub fn write_json_atomic(path: &Path, value: &impl serde::Serialize) -> Result<(), ConfigError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "JSON path needs a file name")
    })?;
    let (temp, mut file) = loop {
        let mut temp_name = name.to_os_string();
        temp_name.push(format!(
            ".{}.{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let temp = path.with_file_name(temp_name);
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let result = (|| {
        serde_json::to_writer_pretty(&mut file, value)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn merge(base: &mut Value, user: Value) {
    match (base, user) {
        (Value::Object(base), Value::Object(user)) => {
            for (key, value) in user {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, user) => *base = user,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct IslandConfig {
    pub edge: Edge,
    pub pos: f64,
    pub screen: u64,
    pub theme: ThemeMode,
    pub font_family: String,
    pub font_color: Rgba,
    pub scale: f64,
    pub blur_fps: u64,
    pub exclude_from_capture: bool,
    pub keep_on_top: bool,
    pub passthrough: bool,
    pub expand_mode: String,
    pub motion: MotionMode,
    pub compact_view: String,
    pub gpu_preference: String,
}

impl IslandConfig {
    pub fn island_palette(&self, theme: &Palette) -> Palette {
        let mut palette = *theme;
        // Keep the black default readable when automatic mode selects dark glass.
        if !theme.dark || self.font_color != Rgba::rgb(0) {
            palette.text = self.font_color;
        }
        palette
    }
}

impl From<&Config> for IslandConfig {
    fn from(config: &Config) -> Self {
        Self {
            edge: Edge::from_str_lossy(config.get_str("island.edge").unwrap_or("top")),
            pos: config.get_f64("island.pos").unwrap_or(0.5),
            screen: config.get_u64("island.screen").unwrap_or(0),
            theme: ThemeMode::from_str_lossy(config.get_str("island.theme").unwrap_or("auto")),
            font_family: config
                .get_str("island.font_family")
                .unwrap_or_default()
                .into(),
            font_color: config
                .get_str("island.font_color")
                .and_then(Rgba::from_hex)
                .unwrap_or(Rgba::rgb(0)),
            scale: config.get_f64("island.scale").unwrap_or(1.0),
            blur_fps: config.get_u64("island.blur_fps").unwrap_or(8),
            exclude_from_capture: config
                .get_bool("island.exclude_from_capture")
                .unwrap_or(false),
            keep_on_top: config.get_bool("island.keep_on_top").unwrap_or(true),
            passthrough: config.get_bool("island.passthrough").unwrap_or(false),
            expand_mode: config
                .get_str("island.expand_mode")
                .unwrap_or("hover")
                .into(),
            motion: MotionMode::from_str_lossy(config.get_str("island.motion").unwrap_or("full")),
            compact_view: config
                .get_str("island.compact_view")
                .unwrap_or("clock")
                .into(),
            gpu_preference: config
                .get_str("island.gpu_preference")
                .unwrap_or("auto")
                .into(),
        }
    }
}
