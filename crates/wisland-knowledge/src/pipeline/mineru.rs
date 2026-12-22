use std::{
    env,
    io::{Cursor, Read},
    path::Path,
    time::Duration,
};

use reqwest::Client;
use serde_json::{Value, json};
use tracing::warn;

use crate::client::validate_server_url;

const STATUS_LIMIT: usize = 1024 * 1024;
const ZIP_LIMIT: usize = 64 * 1024 * 1024;
const PARSE_LIMIT: usize = 8 * 1024 * 1024;

async fn limited_body(mut response: reqwest::Response, limit: usize) -> Option<Vec<u8>> {
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|len| len > limit as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > limit - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

async fn status_json(req: reqwest::RequestBuilder) -> Option<Value> {
    let bytes = limited_body(req.send().await.ok()?, STATUS_LIMIT).await?;
    serde_json::from_slice(&bytes).ok()
}

pub const CLOUD_DEFAULT_URL: &str = "https://mineru.net";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MinerUMode {
    #[default]
    Off,
    CloudV4,
    SelfHosted,
}

impl MinerUMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cloud" | "cloud_v4" | "v4" | "api" => Self::CloudV4,
            "self_hosted" | "selfhosted" | "local" | "custom" => Self::SelfHosted,
            _ => Self::Off,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::CloudV4 => "cloud",
            Self::SelfHosted => "self_hosted",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MinerUConfig {
    pub mode: MinerUMode,
    pub api_url: String,
    pub token: String,
}

impl MinerUConfig {
    pub fn from_env() -> Self {
        let raw_mode = env::var("MINERU_MODE").unwrap_or_default();
        let api_url = env::var("MINERU_API_URL")
            .unwrap_or_default()
            .trim()
            .to_owned();
        let token = env::var("MINERU_TOKEN")
            .unwrap_or_default()
            .trim()
            .to_owned();
        let mode = if !raw_mode.trim().is_empty() {
            MinerUMode::parse(&raw_mode)
        } else if !api_url.is_empty() {
            MinerUMode::SelfHosted
        } else if !token.is_empty() {
            MinerUMode::CloudV4
        } else {
            MinerUMode::Off
        };
        Self {
            mode,
            api_url: if mode == MinerUMode::CloudV4 {
                CLOUD_DEFAULT_URL.into()
            } else {
                api_url
            },
            token,
        }
    }

    pub fn is_enabled(&self) -> bool {
        match self.mode {
            MinerUMode::Off => false,
            MinerUMode::CloudV4 => !self.token.trim().is_empty(),
            MinerUMode::SelfHosted => !self.api_url.trim().is_empty(),
        }
    }

    pub fn supports(&self, kind: &str, filename: &str) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let ext = Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match kind {
            "document" => matches!(ext.as_str(), "pdf" | "doc" | "docx" | "ppt" | "pptx"),
            "image" => matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp"),
            _ => false,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self.mode {
            MinerUMode::Off => Ok(()),
            MinerUMode::CloudV4 if self.token.trim().is_empty() => {
                Err("请填写 MinerU 云端 Token".into())
            }
            MinerUMode::CloudV4 => Ok(()),
            MinerUMode::SelfHosted => validate_server_url(&self.api_url)
                .map(|_| ())
                .map_err(|e| e.to_string()),
        }
    }

    pub async fn parse_to_markdown(&self, filename: &str, bytes: &[u8]) -> Option<String> {
        if !self.is_enabled() || bytes.is_empty() || bytes.len() > 200 * 1024 * 1024 {
            return None;
        }
        let base = match self.mode {
            MinerUMode::Off => return None,
            MinerUMode::CloudV4 => CLOUD_DEFAULT_URL.to_owned(),
            MinerUMode::SelfHosted => validate_server_url(&self.api_url).ok()?,
        };
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120));
        if base.starts_with("http://") {
            builder = builder.no_proxy();
        }
        let client = builder.build().ok()?;
        let outcome = tokio::time::timeout(Duration::from_secs(300), async {
            match self.mode {
                MinerUMode::Off => None,
                MinerUMode::CloudV4 => self.parse_cloud_v4(&client, &base, filename, bytes).await,
                MinerUMode::SelfHosted => {
                    self.parse_self_hosted(&client, &base, filename, bytes)
                        .await
                }
            }
        })
        .await
        .ok()
        .flatten();
        if outcome.is_none() {
            warn!(
                mode = self.mode.as_str(),
                filename, "MinerU parse returned no content, falling back to local parser"
            );
        }
        outcome
    }

    async fn parse_cloud_v4(
        &self,
        client: &Client,
        base: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Option<String> {
        let batch_url = format!("{base}/api/v4/file-urls/batch");
        let init = status_json(client.post(&batch_url).bearer_auth(self.token.trim()).json(
            &json!({
                "enable_formula": true,
                "enable_table": true,
                "files": [{ "name": filename, "is_ocr": true }]
            }),
        ))
        .await?;

        let batch_id = init["data"]["batch_id"].as_str()?;
        let upload_url = init["data"]["file_urls"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)?;

        // Presigned OSS URL: do NOT attach Bearer auth.
        let put_client = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(180))
            .build()
            .ok()?;
        if !put_client
            .put(upload_url)
            .body(bytes.to_vec())
            .send()
            .await
            .ok()?
            .status()
            .is_success()
        {
            return None;
        }

        let poll_url = format!("{base}/api/v4/extract-results/batch/{batch_id}");
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let status = status_json(client.get(&poll_url).bearer_auth(self.token.trim())).await?;
            let entry = status["data"]["extract_result"]
                .as_array()
                .and_then(|arr| arr.first())?;
            match entry["state"].as_str().unwrap_or_default() {
                "done" => {
                    let zip_url = entry["full_zip_url"].as_str()?;
                    let zip_bytes =
                        limited_body(put_client.get(zip_url).send().await.ok()?, ZIP_LIMIT).await?;
                    return extract_markdown_from_zip(&zip_bytes);
                }
                "failed" => return None,
                _ => {}
            }
        }
        None
    }

    async fn parse_self_hosted(
        &self,
        client: &Client,
        base: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Option<String> {
        let url = if base.ends_with("/file_parse") {
            base.to_owned()
        } else {
            format!("{base}/file_parse")
        };
        let part = reqwest::multipart::Part::bytes(bytes.to_vec()).file_name(filename.to_owned());
        let form = reqwest::multipart::Form::new()
            .part("files", part)
            .text("return_md", "true");
        let mut req = client.post(&url).multipart(form);
        if !self.token.trim().is_empty() {
            req = req.bearer_auth(self.token.trim());
        }
        let resp = req.send().await.ok()?;
        let plain = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/plain") || v.starts_with("text/markdown"));
        let body = String::from_utf8(limited_body(resp, PARSE_LIMIT).await?).ok()?;
        if let Ok(val) = serde_json::from_str::<Value>(&body) {
            return extract_self_hosted_markdown(&val);
        }
        if !plain {
            return None;
        }
        let trimmed = body.trim();
        (!trimmed.is_empty()).then(|| trimmed.chars().take(256_000).collect())
    }
}

pub(crate) fn extract_markdown_from_zip(zip_bytes: &[u8]) -> Option<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).ok()?;
    let mut preferred = None;
    let mut fallback = None;
    for i in 0..archive.len() {
        let Ok(file) = archive.by_index(i) else {
            continue;
        };
        let name = file.name().to_owned();
        if name.ends_with("/full.md") || name == "full.md" {
            preferred = Some(name);
            break;
        }
        if fallback.is_none() && name.ends_with(".md") {
            fallback = Some(name);
        }
    }
    let target = preferred.or(fallback)?;
    let file = archive.by_name(&target).ok()?;
    let mut bytes = Vec::new();
    file.take(512 * 1024).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(crate) fn extract_self_hosted_markdown(value: &Value) -> Option<String> {
    for key in ["md_content", "markdown", "content"] {
        if let Some(s) = value[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.chars().take(256_000).collect());
        }
        if let Some(s) = value["data"][key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.chars().take(256_000).collect());
        }
    }
    if let Some(results) = value["results"].as_object() {
        let mut combined = Vec::new();
        for entry in results.values() {
            if let Some(md) = entry["md_content"]
                .as_str()
                .or_else(|| entry["markdown"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                combined.push(md);
            }
        }
        if !combined.is_empty() {
            return Some(combined.join("\n\n").chars().take(256_000).collect());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[tokio::test]
    async fn response_limit_applies_even_without_content_length() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            assert!(conn.read(&mut request).await.unwrap() > 0);
            conn.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n").await.unwrap();
        });
        let response = Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}"))
            .send()
            .await
            .unwrap();
        assert!(limited_body(response, 5).await.is_none());
        server.await.unwrap();
    }

    #[test]
    fn extracts_full_md_from_mineru_zip() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("doc/other.md", zip::write::SimpleFileOptions::default())
            .unwrap();
        write!(zip, "other").unwrap();
        zip.start_file("doc/full.md", zip::write::SimpleFileOptions::default())
            .unwrap();
        write!(zip, "# Formula\n$$E=mc^2$$").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        assert_eq!(
            extract_markdown_from_zip(&bytes).as_deref(),
            Some("# Formula\n$$E=mc^2$$")
        );
    }

    #[test]
    fn extracts_markdown_from_self_hosted_response_shapes() {
        assert_eq!(
            extract_self_hosted_markdown(&json!({
                "results": { "paper": { "md_content": "# Paper\nTable" } }
            }))
            .as_deref(),
            Some("# Paper\nTable")
        );
        assert_eq!(
            extract_self_hosted_markdown(&json!({ "md_content": "Direct MD" })).as_deref(),
            Some("Direct MD")
        );
    }
}
