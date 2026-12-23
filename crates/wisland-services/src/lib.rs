use std::sync::OnceLock;
use std::time::Duration;

pub mod dsh;
pub mod fund_workflows;
pub mod funds;
pub mod investment_prices;
pub mod lyrics;
pub mod stocks;
pub mod translate;
pub mod updater;
pub mod weather;

/// Process-wide shared HTTP client for standard read-only services (stocks,
/// weather, lyrics). Keeps TLS state and connection pools bounded without
/// affecting services that require custom proxy or redirect policies.
pub fn shared_http_client() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(8))
                .pool_max_idle_per_host(2)
                .pool_idle_timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        })
        .clone()
}

pub use translate::{
    DictEntry, LANGUAGES, LanguageOption, TranslateEngine, TranslateError, TranslateRequest,
    TranslateService, TranslationResult, find_language, language_label, shared_translate_service,
};
pub use updater::{UpdateInfo, UpdateStatus, check_github_release, is_newer_version};
