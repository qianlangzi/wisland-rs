use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use reqwest::Client;
use reqwest::header::{COOKIE, REFERER, SET_COOKIE};
use serde_json::Value;
use tokio::sync::Mutex;

const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const BING_TOKEN_TTL: Duration = Duration::from_secs(25 * 60);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TranslateEngine {
    #[default]
    Auto,
    Google,
    Bing,
    MyMemory,
}

impl TranslateEngine {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Google, Self::Bing, Self::MyMemory];

    pub fn from_id(id: &str) -> Self {
        match id.trim().to_ascii_lowercase().as_str() {
            "google" => Self::Google,
            "bing" | "microsoft" => Self::Bing,
            "mymemory" => Self::MyMemory,
            _ => Self::Auto,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Google => "google",
            Self::Bing => "bing",
            Self::MyMemory => "mymemory",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Google => "Google",
            Self::Bing => "Bing",
            Self::MyMemory => "MyMemory",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Google,
            Self::Google => Self::Bing,
            Self::Bing => Self::MyMemory,
            Self::MyMemory => Self::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LanguageOption {
    pub code: &'static str,
    pub label: &'static str,
    pub google_code: &'static str,
    pub bing_code: &'static str,
    pub mymemory_code: &'static str,
}

pub const LANGUAGES: &[LanguageOption] = &[
    LanguageOption {
        code: "zh-CN",
        label: "简体中文",
        google_code: "zh-CN",
        bing_code: "zh-Hans",
        mymemory_code: "zh-CN",
    },
    LanguageOption {
        code: "en",
        label: "英语",
        google_code: "en",
        bing_code: "en",
        mymemory_code: "en",
    },
    LanguageOption {
        code: "ja",
        label: "日语",
        google_code: "ja",
        bing_code: "ja",
        mymemory_code: "ja",
    },
    LanguageOption {
        code: "ko",
        label: "韩语",
        google_code: "ko",
        bing_code: "ko",
        mymemory_code: "ko",
    },
    LanguageOption {
        code: "zh-TW",
        label: "繁体中文",
        google_code: "zh-TW",
        bing_code: "zh-Hant",
        mymemory_code: "zh-TW",
    },
    LanguageOption {
        code: "fr",
        label: "法语",
        google_code: "fr",
        bing_code: "fr",
        mymemory_code: "fr",
    },
    LanguageOption {
        code: "de",
        label: "德语",
        google_code: "de",
        bing_code: "de",
        mymemory_code: "de",
    },
    LanguageOption {
        code: "es",
        label: "西班牙语",
        google_code: "es",
        bing_code: "es",
        mymemory_code: "es",
    },
    LanguageOption {
        code: "ru",
        label: "俄语",
        google_code: "ru",
        bing_code: "ru",
        mymemory_code: "ru",
    },
    LanguageOption {
        code: "it",
        label: "意大利语",
        google_code: "it",
        bing_code: "it",
        mymemory_code: "it",
    },
    LanguageOption {
        code: "pt",
        label: "葡萄牙语",
        google_code: "pt",
        bing_code: "pt",
        mymemory_code: "pt",
    },
    LanguageOption {
        code: "ar",
        label: "阿拉伯语",
        google_code: "ar",
        bing_code: "ar",
        mymemory_code: "ar",
    },
    LanguageOption {
        code: "th",
        label: "泰语",
        google_code: "th",
        bing_code: "th",
        mymemory_code: "th",
    },
    LanguageOption {
        code: "vi",
        label: "越南语",
        google_code: "vi",
        bing_code: "vi",
        mymemory_code: "vi",
    },
    LanguageOption {
        code: "id",
        label: "印尼语",
        google_code: "id",
        bing_code: "id",
        mymemory_code: "id",
    },
    LanguageOption {
        code: "ms",
        label: "马来语",
        google_code: "ms",
        bing_code: "ms",
        mymemory_code: "ms",
    },
    LanguageOption {
        code: "nl",
        label: "荷兰语",
        google_code: "nl",
        bing_code: "nl",
        mymemory_code: "nl",
    },
    LanguageOption {
        code: "tr",
        label: "土耳其语",
        google_code: "tr",
        bing_code: "tr",
        mymemory_code: "tr",
    },
    LanguageOption {
        code: "pl",
        label: "波兰语",
        google_code: "pl",
        bing_code: "pl",
        mymemory_code: "pl",
    },
    LanguageOption {
        code: "uk",
        label: "乌克兰语",
        google_code: "uk",
        bing_code: "uk",
        mymemory_code: "uk",
    },
];

/// Resolves a language code or Chinese label to a built-in [`LanguageOption`].
pub fn find_language(query: &str) -> Option<&'static LanguageOption> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let lower = q.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "zh" | "zh-cn" | "zh-hans" | "zh_cn" | "中文"
    ) {
        return Some(&LANGUAGES[0]);
    }
    if matches!(lower.as_str(), "zh-tw" | "zh-hant" | "zh_tw" | "zh-hk") {
        return LANGUAGES.iter().find(|l| l.code == "zh-TW");
    }
    LANGUAGES.iter().find(|l| {
        l.label == q
            || l.code.eq_ignore_ascii_case(q)
            || l.google_code.eq_ignore_ascii_case(q)
            || l.bing_code.eq_ignore_ascii_case(q)
    })
}

pub fn language_label(code_or_label: &str) -> String {
    let trimmed = code_or_label.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return "自动检测".into();
    }
    if let Some(opt) = find_language(trimmed) {
        return opt.label.into();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "sv" => "瑞典语".into(),
        "da" => "丹麦语".into(),
        "no" | "nb" => "挪威语".into(),
        "fi" => "芬兰语".into(),
        "el" => "希腊语".into(),
        "he" | "iw" => "希伯来语".into(),
        "hi" => "印地语".into(),
        "cs" => "捷克语".into(),
        "ro" => "罗马尼亚语".into(),
        "hu" => "匈牙利语".into(),
        "fa" => "波斯语".into(),
        "bn" => "孟加拉语".into(),
        "ta" => "泰米尔语".into(),
        "my" => "缅甸语".into(),
        "km" => "高棉语".into(),
        "lo" => "老挝语".into(),
        "tl" | "fil" => "菲律宾语".into(),
        _ => trimmed.to_owned(),
    }
}

#[derive(Clone, Debug)]
pub struct TranslateRequest {
    pub engine: TranslateEngine,
    pub source_lang: String,
    pub target_lang: String,
    pub smart_flip: bool,
}

impl Default for TranslateRequest {
    fn default() -> Self {
        Self {
            engine: TranslateEngine::Auto,
            source_lang: "auto".into(),
            target_lang: "zh-CN".into(),
            smart_flip: true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DictEntry {
    pub pos: String,
    pub terms: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranslationResult {
    pub translated_text: String,
    pub detected_lang: Option<String>,
    pub detected_code: Option<String>,
    pub effective_target: String,
    pub engine_used: TranslateEngine,
    pub phonetic: Option<String>,
    pub dict: Vec<DictEntry>,
}

#[derive(Debug, thiserror::Error)]
pub enum TranslateError {
    #[error("请输入需要翻译的文本")]
    EmptyText,
    #[error("网络请求失败: {0}")]
    Request(#[source] reqwest::Error),
    #[error("接口返回 HTTP {0}")]
    HttpStatus(reqwest::StatusCode),
    #[error("未解析到译文")]
    MissingText,
    #[error("Bing 令牌获取失败")]
    BingTokenFailed,
    #[error("所有免费翻译引擎均不可用（{0}）")]
    AllEnginesFailed(String),
}

struct BingAuth {
    ig: String,
    key: String,
    token: String,
    cookies: String,
    fetched_at: Instant,
}

pub struct TranslateService {
    client: Client,
    bing_auth: Mutex<Option<BingAuth>>,
}

pub fn shared_translate_service() -> &'static TranslateService {
    static SERVICE: OnceLock<TranslateService> = OnceLock::new();
    SERVICE.get_or_init(|| {
        TranslateService::new().unwrap_or_else(|_| TranslateService {
            client: crate::shared_http_client(),
            bing_auth: Mutex::new(None),
        })
    })
}

impl TranslateService {
    pub fn new() -> Result<Self, TranslateError> {
        let client = Client::builder()
            .user_agent(CHROME_UA)
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(4))
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| TranslateError::Request(e.without_url()))?;
        Ok(Self {
            client,
            bing_auth: Mutex::new(None),
        })
    }

    pub async fn translate(
        &self,
        req: &TranslateRequest,
        text: &str,
    ) -> Result<TranslationResult, TranslateError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(TranslateError::EmptyText);
        }
        let source_code = normalize_source(&req.source_lang);
        let target_opt =
            resolve_effective_target(&source_code, &req.target_lang, trimmed, req.smart_flip);

        match req.engine {
            TranslateEngine::Google => {
                self.translate_google(&source_code, target_opt, trimmed)
                    .await
            }
            TranslateEngine::Bing => self.translate_bing(&source_code, target_opt, trimmed).await,
            TranslateEngine::MyMemory => {
                self.translate_mymemory(&source_code, target_opt, trimmed)
                    .await
            }
            TranslateEngine::Auto => {
                self.translate_auto_race(&source_code, target_opt, trimmed)
                    .await
            }
        }
    }

    /// Races primary free engines concurrently so the fastest healthy engine
    /// wins immediately instead of waiting sequentially on slow/blocked timeouts.
    async fn translate_auto_race(
        &self,
        source_code: &str,
        target: &'static LanguageOption,
        text: &str,
    ) -> Result<TranslationResult, TranslateError> {
        let g_sl = if source_code == "auto" {
            "auto"
        } else {
            find_language(source_code).map_or(source_code, |l| l.google_code)
        };
        let mut errors = Vec::new();

        // Stage 1: Race Google single (dict + phonetics, ~200ms) vs Bing CN (direct, ~300ms)
        let google_fut = self.translate_google_single(g_sl, target.google_code, target.label, text);
        let bing_fut = self.translate_bing(source_code, target, text);
        tokio::pin!(google_fut);
        tokio::pin!(bing_fut);

        let mut google_done = false;
        let mut bing_done = false;
        while !(google_done && bing_done) {
            tokio::select! {
                res = &mut google_fut, if !google_done => {
                    google_done = true;
                    match res {
                        Ok(out) => return Ok(out),
                        Err(e) => {
                            tracing::debug!("Auto race Google failed: {e}");
                            errors.push(format!("Google: {e}"));
                        }
                    }
                }
                res = &mut bing_fut, if !bing_done => {
                    bing_done = true;
                    match res {
                        Ok(out) => return Ok(out),
                        Err(e) => {
                            tracing::debug!("Auto race Bing failed: {e}");
                            errors.push(format!("Bing: {e}"));
                        }
                    }
                }
            }
        }

        // Stage 2: Fallback race Google clients5 vs MyMemory
        let c5_fut = self.translate_google_clients5(g_sl, target.google_code, target.label, text);
        let mm_fut = self.translate_mymemory(source_code, target, text);
        tokio::pin!(c5_fut);
        tokio::pin!(mm_fut);

        let mut c5_done = false;
        let mut mm_done = false;
        while !(c5_done && mm_done) {
            tokio::select! {
                res = &mut c5_fut, if !c5_done => {
                    c5_done = true;
                    match res {
                        Ok(out) => return Ok(out),
                        Err(e) => errors.push(format!("GoogleC5: {e}")),
                    }
                }
                res = &mut mm_fut, if !mm_done => {
                    mm_done = true;
                    match res {
                        Ok(out) => return Ok(out),
                        Err(e) => errors.push(format!("MyMemory: {e}")),
                    }
                }
            }
        }

        Err(TranslateError::AllEnginesFailed(errors.join("; ")))
    }

    async fn translate_google(
        &self,
        source_code: &str,
        target: &'static LanguageOption,
        text: &str,
    ) -> Result<TranslationResult, TranslateError> {
        let sl = if source_code == "auto" {
            "auto"
        } else {
            find_language(source_code).map_or(source_code, |l| l.google_code)
        };
        let tl = target.google_code;

        match self
            .translate_google_single(sl, tl, target.label, text)
            .await
        {
            Ok(res) => Ok(res),
            Err(primary_err) => {
                tracing::debug!("Google single endpoint failed ({primary_err}), trying clients5");
                self.translate_google_clients5(sl, tl, target.label, text)
                    .await
            }
        }
    }

    async fn translate_google_single(
        &self,
        sl: &str,
        tl: &str,
        target_label: &str,
        text: &str,
    ) -> Result<TranslationResult, TranslateError> {
        let base_url = "https://translate.googleapis.com/translate_a/single";
        let resp = if text.len() <= 1200 {
            self.client
                .get(base_url)
                .query(&[
                    ("client", "dict-chrome-ex"),
                    ("sl", sl),
                    ("tl", tl),
                    ("dt", "t"),
                    ("dt", "bd"),
                    ("dt", "rm"),
                    ("q", text),
                ])
                .send()
                .await
                .map_err(|e| TranslateError::Request(e.without_url()))?
        } else {
            self.client
                .post(base_url)
                .query(&[
                    ("client", "dict-chrome-ex"),
                    ("sl", sl),
                    ("tl", tl),
                    ("dt", "t"),
                    ("dt", "bd"),
                    ("dt", "rm"),
                ])
                .form(&[("q", text)])
                .send()
                .await
                .map_err(|e| TranslateError::Request(e.without_url()))?
        };
        if !resp.status().is_success() {
            return Err(TranslateError::HttpStatus(resp.status()));
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| TranslateError::Request(e.without_url()))?;
        parse_google_single(&body, target_label).ok_or(TranslateError::MissingText)
    }

    async fn translate_google_clients5(
        &self,
        sl: &str,
        tl: &str,
        target_label: &str,
        text: &str,
    ) -> Result<TranslationResult, TranslateError> {
        let resp = self
            .client
            .post("https://clients5.google.com/translate_a/t")
            .query(&[("client", "dict-chrome-ex"), ("sl", sl), ("tl", tl)])
            .form(&[("q", text)])
            .send()
            .await
            .map_err(|e| TranslateError::Request(e.without_url()))?;
        if !resp.status().is_success() {
            return Err(TranslateError::HttpStatus(resp.status()));
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| TranslateError::Request(e.without_url()))?;
        parse_google_clients5(&body, target_label).ok_or(TranslateError::MissingText)
    }

    async fn fetch_bing_auth(
        &self,
        force_refresh: bool,
    ) -> Result<(String, String, String, String), TranslateError> {
        let mut guard = self.bing_auth.lock().await;
        if !force_refresh
            && let Some(cached) = guard.as_ref()
            && cached.fetched_at.elapsed() < BING_TOKEN_TTL
        {
            return Ok((
                cached.ig.clone(),
                cached.key.clone(),
                cached.token.clone(),
                cached.cookies.clone(),
            ));
        }

        let resp = self
            .client
            .get("https://cn.bing.com/translator")
            .send()
            .await
            .map_err(|e| TranslateError::Request(e.without_url()))?;
        if !resp.status().is_success() {
            return Err(TranslateError::HttpStatus(resp.status()));
        }
        let cookies = resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|raw| raw.split(';').next())
            .collect::<Vec<_>>()
            .join("; ");
        let html = resp
            .text()
            .await
            .map_err(|e| TranslateError::Request(e.without_url()))?;
        let (ig, key, token) = parse_bing_auth(&html).ok_or(TranslateError::BingTokenFailed)?;
        *guard = Some(BingAuth {
            ig: ig.clone(),
            key: key.clone(),
            token: token.clone(),
            cookies: cookies.clone(),
            fetched_at: Instant::now(),
        });
        Ok((ig, key, token, cookies))
    }

    async fn translate_bing(
        &self,
        source_code: &str,
        target: &'static LanguageOption,
        text: &str,
    ) -> Result<TranslationResult, TranslateError> {
        let from_lang = if source_code == "auto" {
            "auto-detect"
        } else {
            find_language(source_code).map_or(source_code, |l| l.bing_code)
        };
        let to_lang = target.bing_code;

        for attempt in 0..2 {
            let (ig, key, token, cookies) = self.fetch_bing_auth(attempt > 0).await?;
            let url = format!(
                "https://cn.bing.com/ttranslatev3?isVertical=1&IG={ig}&IID=translator.5028.1"
            );
            let mut req_builder = self
                .client
                .post(&url)
                .header(REFERER, "https://cn.bing.com/translator")
                .form(&[
                    ("fromLang", from_lang),
                    ("to", to_lang),
                    ("text", text),
                    ("token", token.as_str()),
                    ("key", key.as_str()),
                ]);
            if !cookies.is_empty() {
                req_builder = req_builder.header(COOKIE, cookies.as_str());
            }
            let resp = req_builder
                .send()
                .await
                .map_err(|e| TranslateError::Request(e.without_url()))?;
            if !resp.status().is_success() {
                if attempt == 0 {
                    continue;
                }
                return Err(TranslateError::HttpStatus(resp.status()));
            }
            let body: Value = resp
                .json()
                .await
                .map_err(|e| TranslateError::Request(e.without_url()))?;
            if let Some(res) = parse_bing_response(&body, target.label) {
                return Ok(res);
            }
            // Empty or token-error JSON -> refresh token once and retry
            if attempt == 0 {
                continue;
            }
        }
        Err(TranslateError::MissingText)
    }

    async fn translate_mymemory(
        &self,
        source_code: &str,
        target: &'static LanguageOption,
        text: &str,
    ) -> Result<TranslationResult, TranslateError> {
        let sl = if source_code == "auto" {
            guess_source_code(text)
        } else {
            find_language(source_code).map_or(source_code, |l| l.mymemory_code)
        };
        let tl = target.mymemory_code;
        let langpair = format!("{sl}|{tl}");
        let resp = self
            .client
            .get("https://api.mymemory.translated.net/get")
            .query(&[("q", text), ("langpair", &langpair)])
            .send()
            .await
            .map_err(|e| TranslateError::Request(e.without_url()))?;
        if !resp.status().is_success() {
            return Err(TranslateError::HttpStatus(resp.status()));
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|e| TranslateError::Request(e.without_url()))?;
        parse_mymemory_response(&body, sl, target.label).ok_or(TranslateError::MissingText)
    }
}

fn normalize_source(src: &str) -> String {
    let trimmed = src.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") || trimmed == "自动检测" {
        return "auto".into();
    }
    find_language(trimmed)
        .map(|l| l.code.to_owned())
        .unwrap_or_else(|| trimmed.to_owned())
}

pub fn resolve_effective_target(
    source_code: &str,
    target_lang: &str,
    text: &str,
    smart_flip: bool,
) -> &'static LanguageOption {
    let desired = find_language(target_lang).unwrap_or(&LANGUAGES[0]);
    if !smart_flip || source_code != "auto" {
        return desired;
    }
    if matches!(desired.code, "zh-CN" | "zh-TW") && is_predominantly_chinese(text) {
        return &LANGUAGES[1]; // en
    }
    if desired.code == "en" && is_predominantly_english(text) {
        return &LANGUAGES[0]; // zh-CN
    }
    desired
}

fn is_cjk_ideograph(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3400}'..='\u{4DBF}').contains(&c)
}

fn is_kana(c: char) -> bool {
    ('\u{3040}'..='\u{30FF}').contains(&c)
}

fn is_hangul(c: char) -> bool {
    ('\u{AC00}'..='\u{D7AF}').contains(&c) || ('\u{1100}'..='\u{11FF}').contains(&c)
}

pub fn is_predominantly_chinese(text: &str) -> bool {
    let (mut cjk, mut kana, mut hangul, mut latin) = (0usize, 0usize, 0usize, 0usize);
    for c in text.chars() {
        if is_cjk_ideograph(c) {
            cjk += 1;
        } else if is_kana(c) {
            kana += 1;
        } else if is_hangul(c) {
            hangul += 1;
        } else if c.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    // Exclude Japanese text that contains Kana alongside Kanji.
    if kana > 0 || hangul > 0 {
        return false;
    }
    cjk > 0 && cjk * 2 >= latin
}

pub fn is_predominantly_english(text: &str) -> bool {
    let (mut latin, mut other_alpha) = (0usize, 0usize);
    for c in text.chars() {
        if c.is_ascii_alphabetic() {
            latin += 1;
        } else if c.is_alphabetic() {
            other_alpha += 1;
        }
    }
    latin > 0 && other_alpha == 0
}

fn guess_source_code(text: &str) -> &'static str {
    let (mut cjk, mut kana, mut hangul, mut cyrillic, mut arabic, mut thai) =
        (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    for c in text.chars() {
        if is_kana(c) {
            kana += 1;
        } else if is_hangul(c) {
            hangul += 1;
        } else if is_cjk_ideograph(c) {
            cjk += 1;
        } else if ('\u{0400}'..='\u{04FF}').contains(&c) {
            cyrillic += 1;
        } else if ('\u{0600}'..='\u{06FF}').contains(&c) {
            arabic += 1;
        } else if ('\u{0E00}'..='\u{0E7F}').contains(&c) {
            thai += 1;
        }
    }
    if kana > 0 {
        "ja"
    } else if hangul > 0 {
        "ko"
    } else if cjk > 0 {
        "zh-CN"
    } else if cyrillic > 0 {
        "ru"
    } else if arabic > 0 {
        "ar"
    } else if thai > 0 {
        "th"
    } else {
        "en"
    }
}

fn parse_bing_auth(html: &str) -> Option<(String, String, String)> {
    static RE_IG: OnceLock<Regex> = OnceLock::new();
    static RE_PARAMS: OnceLock<Regex> = OnceLock::new();
    let re_ig = RE_IG.get_or_init(|| Regex::new(r#"IG:"([^"]+)""#).expect("valid IG regex"));
    let re_params = RE_PARAMS.get_or_init(|| {
        Regex::new(r#"params_AbusePreventionHelper\s*=\s*\[(\d+),"([^"]+)""#)
            .expect("valid params regex")
    });
    let ig = re_ig.captures(html)?.get(1)?.as_str().to_owned();
    let caps = re_params.captures(html)?;
    let key = caps.get(1)?.as_str().to_owned();
    let token = caps.get(2)?.as_str().to_owned();
    Some((ig, key, token))
}

pub fn parse_google_single(body: &Value, target_label: &str) -> Option<TranslationResult> {
    let segments = body.get(0)?.as_array()?;
    let mut translated = String::new();
    let mut phonetic = None;
    for seg in segments {
        if let Some(arr) = seg.as_array() {
            if let Some(piece) = arr.first().and_then(Value::as_str) {
                translated.push_str(piece);
            } else {
                // Phonetic / transliteration row often appears as [null, null, "tgt_phonetic", "src_phonetic"]
                let src_ph = arr
                    .get(3)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let tgt_ph = arr
                    .get(2)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if phonetic.is_none() {
                    phonetic = src_ph.or(tgt_ph).map(str::to_owned);
                }
            }
        }
    }
    let translated = translated.trim().to_owned();
    if translated.is_empty() {
        return None;
    }

    let detected_code = body
        .get(2)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let detected_lang = detected_code.as_deref().map(language_label);

    let mut dict = Vec::new();
    if let Some(entries) = body.get(1).and_then(Value::as_array) {
        for entry in entries.iter().take(3) {
            if let Some(arr) = entry.as_array() {
                let pos = arr
                    .first()
                    .and_then(Value::as_str)
                    .map(translate_pos)
                    .unwrap_or_default();
                let terms: Vec<String> = arr
                    .get(1)
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .take(4)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                if !terms.is_empty() {
                    dict.push(DictEntry { pos, terms });
                }
            }
        }
    }

    Some(TranslationResult {
        translated_text: translated,
        detected_lang,
        detected_code,
        effective_target: target_label.to_owned(),
        engine_used: TranslateEngine::Google,
        phonetic,
        dict,
    })
}

fn translate_pos(pos: &str) -> String {
    match pos.trim().to_ascii_lowercase().as_str() {
        "noun" => "n.".into(),
        "verb" => "v.".into(),
        "adjective" => "adj.".into(),
        "adverb" => "adv.".into(),
        "pronoun" => "pron.".into(),
        "preposition" => "prep.".into(),
        "conjunction" => "conj.".into(),
        "interjection" => "int.".into(),
        "abbreviation" => "abbr.".into(),
        other => other.to_owned(),
    }
}

pub fn parse_google_clients5(body: &Value, target_label: &str) -> Option<TranslationResult> {
    // Format: ["translated", "detected_lang"] or [["translated", "detected_lang"]]
    let arr = body.as_array()?;
    let (translated, detected_code) = if let Some(first_str) = arr.first().and_then(Value::as_str) {
        (
            first_str.trim().to_owned(),
            arr.get(1).and_then(Value::as_str).map(str::to_owned),
        )
    } else {
        let inner = arr.first().and_then(Value::as_array)?;
        (
            inner.first()?.as_str()?.trim().to_owned(),
            inner.get(1).and_then(Value::as_str).map(str::to_owned),
        )
    };
    if translated.is_empty() {
        return None;
    }
    let detected_lang = detected_code.as_deref().map(language_label);
    Some(TranslationResult {
        translated_text: translated,
        detected_lang,
        detected_code,
        effective_target: target_label.to_owned(),
        engine_used: TranslateEngine::Google,
        phonetic: None,
        dict: Vec::new(),
    })
}

pub fn parse_bing_response(body: &Value, target_label: &str) -> Option<TranslationResult> {
    let first = body.as_array()?.first()?;
    let translated = first
        .get("translations")?
        .as_array()?
        .first()?
        .get("text")?
        .as_str()?
        .trim()
        .to_owned();
    if translated.is_empty() {
        return None;
    }
    let detected_code = first
        .pointer("/detectedLanguage/language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let detected_lang = detected_code.as_deref().map(language_label);
    Some(TranslationResult {
        translated_text: translated,
        detected_lang,
        detected_code,
        effective_target: target_label.to_owned(),
        engine_used: TranslateEngine::Bing,
        phonetic: None,
        dict: Vec::new(),
    })
}

pub fn parse_mymemory_response(
    body: &Value,
    source_code: &str,
    target_label: &str,
) -> Option<TranslationResult> {
    let status = body
        .get("responseStatus")
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or(200);
    if status != 200 {
        return None;
    }
    let translated = body
        .pointer("/responseData/translatedText")?
        .as_str()?
        .trim()
        .to_owned();
    if translated.is_empty() {
        return None;
    }
    Some(TranslationResult {
        translated_text: translated,
        detected_lang: Some(language_label(source_code)),
        detected_code: Some(source_code.to_owned()),
        effective_target: target_label.to_owned(),
        engine_used: TranslateEngine::MyMemory,
        phonetic: None,
        dict: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn language_lookup_supports_labels_and_provider_codes() {
        assert_eq!(find_language("简体中文").unwrap().code, "zh-CN");
        assert_eq!(find_language("zh-Hans").unwrap().code, "zh-CN");
        assert_eq!(find_language("日语").unwrap().google_code, "ja");
        assert_eq!(find_language("zh-Hant").unwrap().code, "zh-TW");
        assert_eq!(language_label("en"), "英语");
        assert_eq!(language_label("auto"), "自动检测");
    }

    #[test]
    fn smart_flip_swaps_chinese_and_english_automatically() {
        assert_eq!(
            resolve_effective_target("auto", "简体中文", "你好世界", true).code,
            "en"
        );
        assert_eq!(
            resolve_effective_target("auto", "简体中文", "Hello world", true).code,
            "zh-CN"
        );
        // Japanese with Kanji + Kana must NOT be treated as Chinese
        assert_eq!(
            resolve_effective_target("auto", "简体中文", "今日はいい天気です", true).code,
            "zh-CN"
        );
        assert_eq!(
            resolve_effective_target("auto", "en", "Good morning", true).code,
            "zh-CN"
        );
        // Disabled smart_flip preserves target
        assert_eq!(
            resolve_effective_target("auto", "简体中文", "你好世界", false).code,
            "zh-CN"
        );
    }

    #[test]
    fn parses_google_single_with_dictionary_and_phonetic() {
        let body = json!([
            [
                ["偶然性", "serendipity", null, null, 1],
                [null, null, "ǒuránxìng", "ˌserənˈdipədē"]
            ],
            [[
                "noun",
                ["偶然性", "机缘凑巧", "意外发现珍奇事物的本领"],
                null,
                1
            ]],
            "en"
        ]);
        let res = parse_google_single(&body, "简体中文").unwrap();
        assert_eq!(res.translated_text, "偶然性");
        assert_eq!(res.detected_lang.as_deref(), Some("英语"));
        assert_eq!(res.phonetic.as_deref(), Some("ˌserənˈdipədē"));
        assert_eq!(res.dict.len(), 1);
        assert_eq!(res.dict[0].pos, "n.");
        assert_eq!(
            res.dict[0].terms,
            vec!["偶然性", "机缘凑巧", "意外发现珍奇事物的本领"]
        );
    }

    #[test]
    fn parses_google_clients5_and_bing_and_mymemory() {
        let c5 = json!(["你好世界", "en"]);
        let r5 = parse_google_clients5(&c5, "简体中文").unwrap();
        assert_eq!(r5.translated_text, "你好世界");
        assert_eq!(r5.detected_lang.as_deref(), Some("英语"));

        let bing = json!([{
            "detectedLanguage": {"language": "en", "score": 1.0},
            "translations": [{"text": "你好，世界", "to": "zh-Hans"}]
        }]);
        let rb = parse_bing_response(&bing, "简体中文").unwrap();
        assert_eq!(rb.translated_text, "你好，世界");
        assert_eq!(rb.engine_used, TranslateEngine::Bing);

        let mm = json!({
            "responseStatus": 200,
            "responseData": {"translatedText": "你好世界"}
        });
        let rm = parse_mymemory_response(&mm, "en", "简体中文").unwrap();
        assert_eq!(rm.translated_text, "你好世界");
        assert_eq!(rm.engine_used, TranslateEngine::MyMemory);
    }

    #[test]
    fn parses_bing_auth_tokens_from_html() {
        let html = r#"var x={IG:"ABC123DEF"}; var params_AbusePreventionHelper = [1734567890,"secret_tok-1",3600000];"#;
        let (ig, key, token) = parse_bing_auth(html).unwrap();
        assert_eq!(ig, "ABC123DEF");
        assert_eq!(key, "1734567890");
        assert_eq!(token, "secret_tok-1");
    }
}
