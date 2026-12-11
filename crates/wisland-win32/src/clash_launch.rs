use std::{env, fs, path::Path};

use windows::{
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    core::PCWSTR,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClashEndpoint {
    pub base_url: String,
    pub secret: String,
}

/// Read the top-level controller and secret settings from a Clash config.
pub fn parse_clash_controller_yaml(yaml_text: &str) -> Option<ClashEndpoint> {
    let mut controller = None;
    let mut secret = None;
    for line in yaml_text.trim_start_matches('\u{feff}').lines() {
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            match key.trim_end() {
                "external-controller" => controller = yaml_scalar(value),
                "secret" => secret = yaml_scalar(value),
                _ => {}
            }
        }
    }

    let controller = controller?;
    let controller = controller.trim();
    if controller.is_empty() {
        return None;
    }
    let (scheme, address) = controller
        .strip_prefix("http://")
        .map(|address| ("http", address))
        .or_else(|| {
            controller
                .strip_prefix("https://")
                .map(|address| ("https", address))
        })
        .unwrap_or(("http", controller));
    let base_url = if let Some(port) = address
        .strip_prefix(':')
        .or_else(|| address.strip_prefix("0.0.0.0:"))
    {
        format!("{scheme}://127.0.0.1:{port}")
    } else {
        format!("{scheme}://{address}")
    };
    Some(ClashEndpoint {
        base_url,
        secret: secret.unwrap_or_default(),
    })
}

fn yaml_scalar(raw: &str) -> Option<String> {
    let raw = raw.trim_start();
    if raw.starts_with('"') {
        let mut values = serde_json::Deserializer::from_str(raw).into_iter::<String>();
        return values.next()?.ok();
    }
    if let Some(raw) = raw.strip_prefix('\'') {
        let mut chars = raw.chars().peekable();
        let mut decoded = String::new();
        while let Some(ch) = chars.next() {
            if ch == '\'' && chars.next_if_eq(&'\'').is_none() {
                return Some(decoded);
            }
            decoded.push(ch);
        }
        return None;
    }

    let mut after_space = true;
    let end = raw.char_indices().find_map(|(index, ch)| {
        let is_comment = ch == '#' && after_space;
        after_space = ch.is_whitespace();
        is_comment.then_some(index)
    });
    let value = raw[..end.unwrap_or(raw.len())].trim_end();
    (!value.is_empty() && value != "~" && !value.eq_ignore_ascii_case("null"))
        .then(|| value.to_owned())
}

pub fn discover_clash_endpoint(config_dir: &Path) -> Option<ClashEndpoint> {
    ["clash-verge.yaml", "config.yaml"]
        .into_iter()
        .find_map(|name| {
            let yaml = fs::read_to_string(config_dir.join(name)).ok()?;
            parse_clash_controller_yaml(&yaml)
        })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClashMode {
    Rule,
    Global,
    Direct,
}

impl ClashMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rule => "rule",
            Self::Global => "global",
            Self::Direct => "direct",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Rule => "规则模式",
            Self::Global => "全局模式",
            Self::Direct => "直连模式",
        }
    }

    pub fn from_str_lossy(mode: &str) -> Self {
        Self::parse(mode).unwrap_or(Self::Rule)
    }

    fn parse(mode: &str) -> Option<Self> {
        match mode.trim().to_ascii_lowercase().as_str() {
            "rule" => Some(Self::Rule),
            "global" => Some(Self::Global),
            "direct" => Some(Self::Direct),
            _ => None,
        }
    }
}

pub fn parse_clash_mode_json(json_text: &str) -> Option<ClashMode> {
    let configs: serde_json::Value = serde_json::from_str(json_text).ok()?;
    ClashMode::parse(configs.get("mode")?.as_str()?)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LauncherEntry {
    pub name: String,
    pub path: String,
}

/// Expand Windows environment tokens in a single pass, preserving unknown tokens.
pub fn expand_env_vars(raw: &str) -> String {
    let mut expanded = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((prefix, token)) = rest.split_once('%') {
        expanded.push_str(prefix);
        let Some((name, suffix)) = token.split_once('%') else {
            expanded.push('%');
            expanded.push_str(token);
            return expanded;
        };
        match env::var(name) {
            Ok(value) => expanded.push_str(&value),
            Err(_) => {
                expanded.push('%');
                expanded.push_str(name);
                expanded.push('%');
            }
        }
        rest = suffix;
    }
    expanded.push_str(rest);
    expanded
}

/// Ask Windows to open a path without waiting for the launched application to exit.
pub fn launch_app(path: &str) -> bool {
    let path = path.trim();
    let path = path
        .strip_prefix('"')
        .and_then(|path| path.strip_suffix('"'))
        .unwrap_or(path);
    let path = expand_env_vars(path);
    if path.trim().is_empty() || path.contains('\0') {
        return false;
    }
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_controller_and_secret() {
        for (yaml, address, secret) in [
            (
                "external-controller: :9097\nsecret: unquoted#token # comment",
                "127.0.0.1:9097",
                "unquoted#token",
            ),
            (
                "\u{feff}external-controller: '0.0.0.0:9090'\nsecret: 'it''s # secret' # comment",
                "127.0.0.1:9090",
                "it's # secret",
            ),
            (
                r#"external-controller: "127.0.0.1:9097"
secret: "quoted \"secret\"" # comment"#,
                "127.0.0.1:9097",
                "quoted \"secret\"",
            ),
            (
                "external-controller: :9097\nother:\n  secret: nested",
                "127.0.0.1:9097",
                "",
            ),
        ] {
            assert_eq!(
                parse_clash_controller_yaml(yaml),
                Some(ClashEndpoint {
                    base_url: format!("http://{address}"),
                    secret: secret.to_owned(),
                })
            );
        }
        for yaml in [
            "",
            "secret: token",
            "external-controller: # disabled",
            "external-controller: null",
            "nested:\n  external-controller: :9097",
        ] {
            assert_eq!(parse_clash_controller_yaml(yaml), None);
        }
    }

    #[test]
    fn parses_modes_and_round_trips() {
        for (mode, label) in [
            (ClashMode::Rule, "规则模式"),
            (ClashMode::Global, "全局模式"),
            (ClashMode::Direct, "直连模式"),
        ] {
            assert_eq!(ClashMode::from_str_lossy(mode.as_str()), mode);
            assert_eq!(mode.label_zh(), label);
            let json = format!(r#"{{"mode":"{}", "port":9097}}"#, mode.as_str());
            assert_eq!(parse_clash_mode_json(&json), Some(mode));
        }
        assert_eq!(ClashMode::from_str_lossy(" GLOBAL "), ClashMode::Global);
        assert_eq!(ClashMode::from_str_lossy("unknown"), ClashMode::Rule);
        for json in [
            "not JSON",
            "{}",
            r#"{"mode":true}"#,
            r#"{"mode":"unknown"}"#,
        ] {
            assert_eq!(parse_clash_mode_json(json), None);
        }
    }

    #[test]
    fn expands_known_tokens_and_preserves_unknown_ones() {
        let windows = env::var("SystemRoot").expect("Windows sets SystemRoot");
        let raw = r"%SYSTEMROOT%\%WISLAND_LAUNCH_TEST_UNDEFINED%\%SystemRoot%\tail%";
        assert_eq!(
            expand_env_vars(raw),
            format!(r"{windows}\%WISLAND_LAUNCH_TEST_UNDEFINED%\{windows}\tail%")
        );
    }

    #[test]
    fn discovers_config_and_falls_back() {
        struct TempConfig(std::path::PathBuf);
        impl Drop for TempConfig {
            fn drop(&mut self) {
                let _ = fs::remove_file(self.0.join("clash-verge.yaml"));
                let _ = fs::remove_file(self.0.join("config.yaml"));
                let _ = fs::remove_dir(&self.0);
            }
        }

        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("wisland-clash-{}-{id}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let temp = TempConfig(path);
        assert_eq!(discover_clash_endpoint(&temp.0), None);
        fs::write(
            temp.0.join("clash-verge.yaml"),
            "external-controller: :9097\nsecret: sample\n",
        )
        .unwrap();
        fs::write(temp.0.join("config.yaml"), "external-controller: :9090\n").unwrap();
        assert_eq!(
            discover_clash_endpoint(&temp.0),
            Some(ClashEndpoint {
                base_url: "http://127.0.0.1:9097".to_owned(),
                secret: "sample".to_owned(),
            })
        );
        fs::write(temp.0.join("clash-verge.yaml"), "secret: sample\n").unwrap();
        assert_eq!(
            discover_clash_endpoint(&temp.0),
            Some(ClashEndpoint {
                base_url: "http://127.0.0.1:9090".to_owned(),
                secret: String::new(),
            })
        );
    }
}
