use crate::{Job, preview};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::{env, time::Duration};

#[derive(Debug, Clone, Copy)]
pub enum Failure {
    Permanent(&'static str),
    Transient(&'static str),
}
impl From<&'static str> for Failure {
    fn from(message: &'static str) -> Self {
        Self::Permanent(message)
    }
}

pub struct Model {
    pub base: String,
    pub key: String,
    pub name: String,
    pub speech: Option<String>,
    pub client: Client,
}

impl Model {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        // A legacy credential must never be sent to a custom endpoint.
        let (base, key, name) = if let Ok(addr) = env::var("KNOWLEDGE_LLM_BASE") {
            (
                wisland_knowledge::client::validate_server_url(&addr)?,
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
        if name.trim().is_empty() {
            return Err("missing model".into());
        }
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120));
        if base.starts_with("http://") {
            builder = builder.no_proxy()
        }
        Ok(Self {
            base,
            key,
            name,
            speech: env::var("KNOWLEDGE_SPEECH_MODEL")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            client: builder.build()?,
        })
    }

    fn post(&self, route: &str) -> RequestBuilder {
        let req = self.client.post(format!("{}/{route}", self.base));
        if self.key.is_empty() {
            req
        } else {
            req.bearer_auth(&self.key)
        }
    }

    pub async fn process(&self, job: Job, service: &crate::Service) -> Result<Value, Failure> {
        let (job, mut p) = preview::read(job).await;
        let id = job.id.clone();
        let check = || {
            let key = id.clone();
            async move {
                let active: bool = service
                    .query(move |db| {
                        db.query_row(
                            "SELECT state='processing' FROM jobs WHERE id=?",
                            [key],
                            |r| r.get(0),
                        )
                    })
                    .await
                    .map_err(|_| Failure::Transient("无法确认任务状态"))?;
                if !active {
                    return Err(Failure::Permanent("任务已取消"));
                }
                Ok(())
            }
        };
        if let Some(bytes) = p.audio.take()
            && let Some(model) = &self.speech
        {
            check().await?;
            let form = reqwest::multipart::Form::new()
                .text("model", model.clone())
                .part(
                    "file",
                    reqwest::multipart::Part::bytes(bytes).file_name("clip.wav"),
                );
            let reply = read_response(self.post("audio/transcriptions").multipart(form)).await?;
            p.text = reply["text"].as_str().unwrap_or_default().to_owned();
        }
        let limit = if job.deep { 64000 } else { 16000 };
        let text: String = p.text.trim().chars().take(limit).collect();
        if p.images.is_empty() && text.is_empty() {
            let warning = match job.kind.as_str() {
                "video" => "无法抽帧，请检查 FFmpeg 和视频格式",
                "audio" => "请检查 FFmpeg、音频格式和 KNOWLEDGE_SPEECH_MODEL",
                "url" => "未能读取公开网页正文，保留链接，可补充页面文字",
                _ => "未能读取正文，请检查文件格式、加密或扫描件",
            };
            return Ok(
                json!({"status":"source_only","title":job.name,"warning":warning,"read_state":"unavailable","index_only":true,"coverage":{"label":"仅保存原件，未调用摘要模型"},"source_url":p.url.unwrap_or_default()}),
            );
        }
        let prompt = crate::taxonomy::PROMPT;
        let material =
            json!({"filename":job.name,"user":job.meta,"preview":text,"coverage":p.label});
        let mut parts = vec![json!({"type":"text","text":material.to_string()})];
        parts.extend(
            p.images
                .into_iter()
                .map(|url| json!({"type":"image_url","image_url":{"url":url}})),
        );
        let content = if parts.len() == 1 {
            parts[0]["text"].clone()
        } else {
            Value::Array(parts)
        };
        let mut request = json!({"model":self.name,"stream":false,"messages":[{"role":"system","content":prompt},{"role":"user","content":content}]});
        if self.base == "https://api.deepseek.com" {
            request["thinking"] = json!({"type":"disabled"});
            request["response_format"] = json!({"type":"json_object"});
        }
        check().await?;
        let reply = read_response(self.post("chat/completions").json(&request)).await?;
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
        let (category, topic) = crate::taxonomy::classify(&data);
        let sufficient = data["sufficient"] != false;
        let coverage = format!("{}，最多 {limit} 字", p.label);
        let mut result = json!({
            "status":if sufficient {"processed"} else {"source_only"},
            "sufficient":sufficient,"index_only":!job.deep,"read_state":"available","category":category,
            "title":field("title",80),"summary":field("summary",1600),"purpose":field("purpose",300),
            "topic":topic,"tags":list("tags",5,32),"points":list("points",10,4000),
            "metadata_version":job.meta["version"].as_u64().unwrap_or(0),
            "source_url":p.url.unwrap_or_default(),"coverage":{"label":coverage}
        });
        if !sufficient {
            result["warning"] = json!(field("reason", 300))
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
