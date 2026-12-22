use std::{env, future::Future, time::Duration};

use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};

use crate::client::validate_server_url;

use super::{PipelineJob, mineru::MinerUConfig, preview, taxonomy};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Permanent(&'static str),
    Transient(&'static str),
}

impl Failure {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Permanent(m) | Self::Transient(m) => m,
        }
    }
}

impl From<&'static str> for Failure {
    fn from(message: &'static str) -> Self {
        Self::Permanent(message)
    }
}

#[derive(Clone)]
pub struct LlmModel {
    pub base: String,
    pub key: String,
    pub name: String,
    pub speech: Option<String>,
    pub mineru: MinerUConfig,
    pub client: Client,
}

/// Poll cancellation while remote work is pending. Dropping the future stops
/// local waiting and subsequent stages, not work already accepted upstream.
async fn while_active<T, F, Fut>(work: impl Future<Output = T>, check: &mut F) -> Result<T, Failure>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(), Failure>>,
{
    check().await?;
    tokio::pin!(work);
    loop {
        tokio::select! {
            result = &mut work => return Ok(result),
            _ = tokio::time::sleep(Duration::from_secs(2)) => check().await?,
        }
    }
}

impl LlmModel {
    pub fn new(
        base: &str,
        key: &str,
        name: &str,
        speech: Option<String>,
        mineru: MinerUConfig,
    ) -> Result<Self, String> {
        let base = validate_server_url(base).map_err(|e| e.to_string())?;
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err("请填写模型名称".into());
        }
        if key.trim().is_empty()
            && matches!(
                reqwest::Url::parse(&base)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned))
                    .as_deref(),
                Some("api.deepseek.com" | "api.openai.com" | "api.siliconflow.cn")
            )
        {
            return Err("请填写当前服务商的 API Key".into());
        }
        mineru.validate()?;
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120));
        if base.starts_with("http://") {
            builder = builder.no_proxy();
        }
        let client = builder.build().map_err(|e| e.to_string())?;
        Ok(Self {
            base,
            key: key.trim().to_owned(),
            name,
            speech: speech.filter(|v| !v.trim().is_empty()),
            mineru,
            client,
        })
    }

    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        // A legacy credential must never be sent to a custom endpoint.
        let (base, key, name) = if let Ok(addr) = env::var("KNOWLEDGE_LLM_BASE") {
            (
                validate_server_url(&addr)?,
                env::var("KNOWLEDGE_LLM_KEY").unwrap_or_default(),
                env::var("KNOWLEDGE_LLM_MODEL")?,
            )
        } else {
            (
                "https://api.deepseek.com".into(),
                env::var("DEEPSEEK_API_KEY")?,
                env::var("DEEPSEEK_MODEL")?,
            )
        };
        Self::new(
            &base,
            &key,
            &name,
            env::var("KNOWLEDGE_SPEECH_MODEL").ok(),
            MinerUConfig::from_env(),
        )
        .map_err(Into::into)
    }

    fn post(&self, route: &str) -> RequestBuilder {
        let req = self.client.post(format!("{}/{route}", self.base));
        if self.key.is_empty() {
            req
        } else {
            req.bearer_auth(&self.key)
        }
    }

    pub async fn check_connection(&self) -> Result<String, String> {
        // /models is optional and a successful listing does not establish
        // permission to call this specific model. Never include user data here.
        let req = self
            .post("chat/completions")
            .timeout(Duration::from_secs(15))
            .json(&json!({"model":self.name,"stream":false,"max_tokens":32,
                "messages":[{"role":"user","content":"Reply with OK only."}]}));
        let reply = read_response(req)
            .await
            .map_err(|err| err.message().to_owned())?;
        if reply["choices"][0]["message"]["content"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
        {
            return Err("接口可达，但模型未返回有效回复".into());
        }
        let parser = if self.mineru.is_enabled() {
            " · MinerU 已配置（未测试）"
        } else {
            ""
        };
        Ok(format!("模型调用成功 ({}){parser}", self.name))
    }

    pub async fn process<F, Fut>(
        &self,
        job: PipelineJob,
        mut check_active: F,
    ) -> Result<Value, Failure>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<(), Failure>>,
    {
        let (job, mut p) =
            while_active(preview::read(job, &self.mineru), &mut check_active).await?;
        if let Some(bytes) = p.audio.take()
            && let Some(model) = &self.speech
        {
            let form = reqwest::multipart::Form::new()
                .text("model", model.clone())
                .part(
                    "file",
                    reqwest::multipart::Part::bytes(bytes).file_name("clip.wav"),
                );
            let reply = while_active(
                read_response(self.post("audio/transcriptions").multipart(form)),
                &mut check_active,
            )
            .await??;
            p.text = reply["text"].as_str().unwrap_or_default().to_owned();
        }
        let limit = if job.deep { 64000 } else { 16000 };
        let text: String = p.text.trim().chars().take(limit).collect();
        if p.images.is_empty() && text.is_empty() {
            let warning = match job.kind.as_str() {
                "video" => "无法抽帧，请检查 FFmpeg 和视频格式",
                "audio" => "请检查 FFmpeg、音频格式和语音转写模型",
                "url" => "未能读取公开网页正文，保留链接，可补充页面文字",
                _ => "未能读取正文，可能是扫描件或加密文档（可配置 MinerU 解析）",
            };
            return Ok(json!({
                "status": "source_only",
                "title": job.name,
                "warning": warning,
                "read_state": "unavailable",
                "index_only": true,
                "coverage": {"label": "仅保存原件，未调用摘要模型"},
                "source_url": p.url.unwrap_or_default()
            }));
        }
        let allowed_categories = taxonomy::resolve_categories(&job.meta);
        let prompt = taxonomy::build_prompt(&job.meta, &allowed_categories);
        let material = json!({
            "filename": job.name,
            "user": job.meta,
            "preview": text,
            "coverage": p.label
        });
        let mut parts = vec![json!({"type": "text", "text": material.to_string()})];
        parts.extend(
            p.images
                .into_iter()
                .map(|url| json!({"type": "image_url", "image_url": {"url": url}})),
        );
        let content = if parts.len() == 1 {
            parts[0]["text"].clone()
        } else {
            Value::Array(parts)
        };
        let mut request = json!({
            "model": self.name,
            "stream": false,
            "messages": [
                {"role": "system", "content": prompt},
                {"role": "user", "content": content}
            ]
        });
        if self.base == "https://api.deepseek.com" {
            request["thinking"] = json!({"type": "disabled"});
            request["response_format"] = json!({"type": "json_object"});
        }
        let reply = while_active(
            read_response(self.post("chat/completions").json(&request)),
            &mut check_active,
        )
        .await??;
        if reply["choices"][0]["finish_reason"]
            .as_str()
            .is_some_and(|r| r != "stop")
        {
            return Err(Failure::Permanent("模型输出未完整结束"));
        }
        let raw = reply["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("模型未返回正文")?
            .trim();
        let raw = raw
            .strip_prefix("```json")
            .or_else(|| raw.strip_prefix("```"))
            .unwrap_or(raw)
            .trim_end_matches("```")
            .trim();
        let data: Value = serde_json::from_str(raw).map_err(|_| "模型未返回合法的 JSON 索引")?;
        let field = |key: &str, n| clean(&data[key], n);
        let list = |key: &str, n, len| {
            data[key]
                .as_array()
                .into_iter()
                .flatten()
                .take(n)
                .map(|v| clean(v, len))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        };
        if field("title", 80).is_empty() || field("summary", 1600).is_empty() {
            return Err(Failure::Permanent("模型索引缺少标题或摘要"));
        }
        let (category, topic) = taxonomy::classify(&data, &allowed_categories);
        let sufficient = data["sufficient"] != false;
        let coverage = format!("{}，最多 {limit} 字", p.label);
        let mut result = json!({
            "status": if sufficient { "processed" } else { "source_only" },
            "sufficient": sufficient,
            "index_only": !job.deep,
            "read_state": "available",
            "category": category,
            "title": field("title", 80),
            "summary": field("summary", 1600),
            "purpose": field("purpose", 300),
            "topic": topic,
            "tags": list("tags", 5, 32),
            "points": list("points", 10, 4000),
            "metadata_version": job.meta["version"].as_u64().unwrap_or(0),
            "source_url": p.url.unwrap_or_default(),
            "coverage": {"label": coverage}
        });
        if !sufficient {
            result["warning"] = json!(field("reason", 300));
        }
        if job.deep {
            result["original"] = json!(text);
            result["warning"] = json!(format!("{} {}", coverage, field("reason", 300)));
        } else {
            result["content_text"] = json!(text);
        }
        Ok(result)
    }
}

fn clean(v: &Value, n: usize) -> String {
    v.as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(n)
        .filter(|c| !c.is_control())
        .collect::<String>()
        .replace("[[", "［［")
        .replace("]]", "］］")
}

async fn read_response(request: RequestBuilder) -> Result<Value, Failure> {
    let mut response = request
        .send()
        .await
        .map_err(|_| Failure::Transient("无法连接模型接口"))?;
    if !response.status().is_success() {
        return Err(match response.status().as_u16() {
            401 | 403 => Failure::Permanent("模型鉴权失败"),
            408 | 429 | 500 | 502 | 503 | 504 => Failure::Transient("模型服务暂时不可用"),
            _ => Failure::Permanent("模型接口报错，请检查地址和模型能力"),
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Failure::Transient("读取模型结果失败"))?
    {
        if bytes.len() + chunk.len() > 2_000_000 {
            return Err(Failure::Permanent("模型返回过大"));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure::Permanent("模型返回格式错误"))
}
