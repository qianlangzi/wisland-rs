use wisland_core::config::Config;
use wisland_services::translate::{
    TranslateEngine, TranslateRequest, find_language, language_label,
};

pub fn resolve(config: &Config) -> TranslateRequest {
    let engine = TranslateEngine::from_id(config.get_str("translate.engine").unwrap_or("auto"));
    let source_raw = config
        .get_str("translate.source_language")
        .unwrap_or("auto")
        .trim();
    let source_lang = if source_raw.is_empty() || source_raw.eq_ignore_ascii_case("auto") {
        "auto".to_owned()
    } else {
        find_language(source_raw)
            .map(|l| l.code.to_owned())
            .unwrap_or_else(|| "auto".to_owned())
    };
    let target_raw = config
        .get_str("translate.target_language")
        .unwrap_or("zh-CN")
        .trim();
    let target_lang = find_language(target_raw)
        .map(|l| l.code.to_owned())
        .unwrap_or_else(|| "zh-CN".to_owned());
    let smart_flip = config.get_bool("translate.smart_flip").unwrap_or(true);
    TranslateRequest {
        engine,
        source_lang,
        target_lang,
        smart_flip,
    }
}

pub fn sync_view(config: &Config, view: &mut wisland_render::TranslatePageView) {
    let req = resolve(config);
    view.engine_id = req.engine.id().to_owned();
    view.engine_label = req.engine.label().to_owned();
    view.source_lang_code = req.source_lang.clone();
    view.source_lang_label = language_label(&req.source_lang);
    view.target_lang_code = req.target_lang.clone();
    view.target_lang_label = language_label(&req.target_lang);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_free_engine_and_legacy_chinese_target_label() {
        let mut config = Config::default();
        config.set("translate.engine", json!("bing"));
        config.set("translate.source_language", json!("auto"));
        config.set("translate.target_language", json!("简体中文"));
        config.set("translate.smart_flip", json!(false));

        let req = resolve(&config);
        assert_eq!(req.engine, TranslateEngine::Bing);
        assert_eq!(req.source_lang, "auto");
        assert_eq!(req.target_lang, "zh-CN");
        assert!(!req.smart_flip);
    }
}
