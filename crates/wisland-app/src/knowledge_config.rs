use serde_json::Value;
use std::path::PathBuf;
use wisland_core::config::Config;
use wisland_knowledge::{
    LayoutPreset, VaultConfig,
    pipeline::{
        mineru::{MinerUConfig, MinerUMode},
        model::LlmModel,
    },
};
use wisland_win32::expand_env_vars;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnowledgeMode {
    Local,
    Direct,
    Server,
    Ssh,
}

impl KnowledgeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local_only",
            Self::Direct => "direct",
            Self::Server => "server",
            Self::Ssh => "ssh",
        }
    }
}

pub fn mode(config: &Config) -> KnowledgeMode {
    match config
        .get_str("knowledge.mode")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "direct" => KnowledgeMode::Direct,
        "server" => KnowledgeMode::Server,
        "ssh" => KnowledgeMode::Ssh,
        _ => KnowledgeMode::Local,
    }
}

// Apply before health checks as well as saves. A credential belongs to the
// endpoint for which the user entered it, including an API path prefix.
pub fn set_field(config: &mut Config, key: &str, value: Value) {
    if config.get(key) == Some(&value) {
        return;
    }
    let clear = match key {
        "knowledge.llm_base" => Some("knowledge.llm_key"),
        "knowledge.mineru_mode" | "knowledge.mineru_api_url" => Some("knowledge.mineru_token"),
        "knowledge.server_url"
        | "knowledge.ssh_host"
        | "knowledge.ssh_remote_port"
        | "knowledge.ssh_user"
        | "knowledge.ssh_port"
        | "knowledge.ssh_local_port" => Some("knowledge.token"),
        "knowledge.mode" => {
            config.set("knowledge.ssh_enabled", (value == "ssh").into());
            if matches!(value.as_str(), Some("ssh" | "server")) {
                Some("knowledge.token")
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(secret) = clear {
        config.set(secret, "".into());
    }
    config.set(key, value);
}

/// Stable queue identity. Do not include keys, prompts, or other user data.
/// The SSH target matters even when its local forwarding port is unchanged.
pub fn destination(config: &Config) -> String {
    let mode = mode(config);
    let fields: &[&str] = match mode {
        KnowledgeMode::Local => &[],
        KnowledgeMode::Direct => &[
            "knowledge.llm_base",
            "knowledge.mineru_mode",
            "knowledge.mineru_api_url",
        ],
        KnowledgeMode::Server => &["knowledge.server_url"],
        KnowledgeMode::Ssh => &[
            "knowledge.ssh_host",
            "knowledge.ssh_user",
            "knowledge.ssh_port",
            "knowledge.ssh_remote_port",
            "knowledge.ssh_local_port",
        ],
    };
    let values = fields.iter().map(|key| config.get(key)).collect::<Vec<_>>();
    let identity = serde_json::json!([mode.as_str(), values]).to_string();
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, identity.as_bytes()).to_string()
}

pub fn destination_changed(previous: &Config, next: &Config) -> bool {
    destination(previous) != destination(next)
}

pub fn vault_dir(config: &Config) -> Option<PathBuf> {
    let raw = config.get_str("knowledge.vault").unwrap_or_default().trim();
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(expand_env_vars(raw)))
    }
}

pub fn vault_config(config: &Config, vault: Option<&std::path::Path>) -> VaultConfig {
    let raw_layout = config.get_str("knowledge.layout").unwrap_or_default();
    let preset = LayoutPreset::from_config(raw_layout, vault);
    let profile = config
        .get_str("knowledge.profile")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("general")
        .to_owned();
    let categories = crate::config_sync::extract_string_list(config, "knowledge.categories");
    let custom_prompt = config
        .get_str("knowledge.custom_prompt")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let path = |key| config.get_str(key).unwrap_or_default().trim().to_owned();
    let options = wisland_knowledge::vault::VaultOptions {
        inbox: path("knowledge.inbox"),
        resources: path("knowledge.resources"),
        interview_questions: path("knowledge.interview_questions"),
        interview_materials: path("knowledge.interview_materials"),
        attachments: path("knowledge.attachments"),
        index: path("knowledge.index"),
        template: path("knowledge.template"),
        folders: crate::config_sync::extract_string_list(config, "knowledge.folders"),
        link_history: preset == LayoutPreset::Existing
            && config.get_bool("knowledge.link_history") == Some(true),
        remember: config.get_bool("knowledge.remember") == Some(true),
    };
    VaultConfig {
        options,
        preset,
        profile,
        categories,
        custom_prompt,
    }
}

pub fn build_llm_model(config: &Config) -> Result<LlmModel, String> {
    let get = |key| config.get_str(key).unwrap_or_default().trim();
    let base = get("knowledge.llm_base");
    let model = get("knowledge.llm_model");
    let key = get("knowledge.llm_key");
    if base.is_empty() || model.is_empty() {
        return Err("请填写大模型接口地址和模型名称".into());
    }
    let speech = Some(get("knowledge.speech_model").to_owned()).filter(|s| !s.is_empty());
    let mineru_mode = MinerUMode::parse(get("knowledge.mineru_mode"));
    let mineru_url = get("knowledge.mineru_api_url");
    let mineru = MinerUConfig {
        mode: mineru_mode,
        api_url: if mineru_mode == MinerUMode::CloudV4 {
            wisland_knowledge::pipeline::mineru::CLOUD_DEFAULT_URL.into()
        } else {
            mineru_url.into()
        },
        token: get("knowledge.mineru_token").into(),
    };
    if mineru_mode != MinerUMode::Off && !mineru.is_enabled() {
        return Err("请填写 MinerU 服务地址或云端 Token".into());
    }
    LlmModel::new(base, key, model, speech, mineru)
}

pub fn endpoint(config: &Config) -> String {
    if mode(config) == KnowledgeMode::Ssh {
        format!(
            "http://127.0.0.1:{}",
            config.get_u64("knowledge.ssh_local_port").unwrap_or(18767)
        )
    } else {
        config
            .get_str("knowledge.server_url")
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/')
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_settings_migrate_before_default_merge() {
        let path =
            std::env::temp_dir().join(format!("wisland-config-{}.json", uuid::Uuid::new_v4()));
        let load = |knowledge: Value| {
            std::fs::write(&path, json!({"knowledge": knowledge}).to_string()).unwrap();
            Config::read(&path).unwrap()
        };
        let ssh = load(json!({"ssh_enabled":true,"server_url":"https://example.org"}));
        assert_eq!(mode(&ssh), KnowledgeMode::Ssh);
        assert_eq!(endpoint(&ssh), "http://127.0.0.1:18767");
        assert_eq!(ssh.get_u64("knowledge.ssh_remote_port"), Some(8766));
        assert_eq!(vault_config(&ssh, None).preset, LayoutPreset::Para);
        let https = load(json!({"server_url":"https://example.org","layout":"flat"}));
        assert_eq!(mode(&https), KnowledgeMode::Server);
        assert_eq!(vault_config(&https, None).preset, LayoutPreset::Flat);
        let local = load(
            json!({"mode":"local_only","ssh_enabled":true,"server_url":"https://example.org"}),
        );
        assert_eq!(mode(&local), KnowledgeMode::Local);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn credentials_do_not_follow_provider_or_parser_changes() {
        let mut cfg = Config::default();
        cfg.set("knowledge.mode", json!("direct"));
        cfg.set("knowledge.llm_key", json!("old"));
        cfg.set("knowledge.mineru_mode", json!("self_hosted"));
        cfg.set("knowledge.mineru_api_url", json!("http://127.0.0.1:8000"));
        cfg.set("knowledge.mineru_token", json!("private"));
        let before = cfg.clone();
        set_field(
            &mut cfg,
            "knowledge.llm_base",
            json!("http://127.0.0.1:11434/v1"),
        );
        assert!(destination_changed(&before, &cfg));
        assert_eq!(cfg.get_str("knowledge.llm_key"), Some(""));
        let before = cfg.clone();
        set_field(&mut cfg, "knowledge.mineru_mode", json!("cloud"));
        assert!(destination_changed(&before, &cfg));
        assert_eq!(cfg.get_str("knowledge.mineru_token"), Some(""));
        cfg.set("knowledge.mineru_token", json!("cloud"));
        let model = build_llm_model(&cfg).unwrap();
        assert_eq!(
            model.mineru.api_url,
            wisland_knowledge::pipeline::mineru::CLOUD_DEFAULT_URL
        );
    }
}
