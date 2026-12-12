use wisland_core::config::Config;
use wisland_services::translate::{TranslateConfig, TranslateProtocol, builtin_platforms};

pub fn resolve(config: &Config) -> Result<(TranslateConfig, String), String> {
    let get = |key: &str| config.get_str(key).unwrap_or_default().trim();
    let custom = config.get_bool("translate.custom_enabled").unwrap_or(false);
    let platform = get("translate.platform");
    let mut request = TranslateConfig {
        target_lang: get("translate.target_language").into(),
        ..Default::default()
    };
    if request.target_lang.is_empty() {
        request.target_lang = "简体中文".into();
    }
    let name;
    if !custom && !platform.is_empty() {
        let preset = builtin_platforms()
            .iter()
            .find(|preset| preset.id == platform)
            .ok_or_else(|| format!("当前平台暂未接入：{platform}"))?;
        name = preset.name;
        request.protocol = preset.protocol;
        request.base_url = match (platform, get("translate.region")) {
            ("kimi", "global") => "https://api.kimi.ai/coding/v1",
            ("moonshot", "global") => "https://api.moonshot.ai/v1",
            ("minimax", "global") => "https://api.minimax.io/v1",
            ("alibaba", "global") => "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            ("gemini", _) => "https://generativelanguage.googleapis.com/v1beta/openai",
            _ => preset.base_url,
        }
        .into();
        if platform == "gemini" {
            // The integrated version's Gemini setting selects the OpenAI compatibility endpoint.
            request.protocol = TranslateProtocol::OpenAi;
        }
        let model = get("translate.platform_model");
        request.model = if model.is_empty() {
            preset.default_model
        } else {
            model
        }
        .into();
        request.api_key = get(&format!("translate.keys.{platform}")).into();
    } else {
        name = if custom { "自定义接口" } else { "翻译" };
        request.base_url = get("translate.base_url").into();
        request.model = get("translate.model").into();
        request.api_key = get("translate.api_key").into();
        if custom {
            request.protocol = match get("translate.custom_protocol") {
                "openai" | "" => TranslateProtocol::OpenAi,
                "anthropic" => TranslateProtocol::Anthropic,
                "gemini" => TranslateProtocol::Gemini,
                _ => return Err("请选择支持的翻译协议".into()),
            };
            request.anthropic_bearer = get("translate.custom_auth") == "bearer";
            if let Some(value) = config
                .get("translate.custom_headers")
                .filter(|value| !value.is_null())
            {
                request.extra_headers = serde_json::from_value(value.clone())
                    .map_err(|_| "自定义请求头需要使用文本名称和文本值".to_owned())?;
            }
        }
    }
    if request.base_url.is_empty() || request.model.is_empty() {
        return Err("请配置翻译接口地址和模型".into());
    }
    let label = format!("{name} · {}", request.model);
    Ok((request, label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exported_platform_configuration_takes_priority_over_legacy_fields() {
        let mut config = Config::default();
        config.set("translate.platform", json!("kimi"));
        config.set("translate.region", json!("global"));
        config.set("translate.platform_model", json!("my-model"));
        config.set("translate.keys.kimi", json!("selected-key"));
        config.set("translate.api_key", json!("legacy-key"));
        let (request, _) = resolve(&config).unwrap();
        assert_eq!(request.base_url, "https://api.kimi.ai/coding/v1");
        assert_eq!(request.model, "my-model");
        assert_eq!(request.api_key, "selected-key");

        config.set("translate.custom_enabled", json!(true));
        config.set("translate.custom_protocol", json!("anthropic"));
        config.set("translate.custom_auth", json!("bearer"));
        config.set("translate.custom_headers", json!({"X-Project": "wisland"}));
        let (request, _) = resolve(&config).unwrap();
        assert_eq!(request.protocol, TranslateProtocol::Anthropic);
        assert_eq!(request.api_key, "legacy-key");
        assert!(request.anthropic_bearer);
        assert_eq!(request.extra_headers["X-Project"], "wisland");
    }
}
