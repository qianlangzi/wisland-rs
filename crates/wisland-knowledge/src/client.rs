use std::time::Duration;

use reqwest::{Client, RequestBuilder, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Digest;
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::{KnowledgeError, KnowledgeTask, files::source_hasher};

pub fn validate_server_url(url: &str) -> Result<String, KnowledgeError> {
    let url = url.trim();
    let invalid = KnowledgeError::InvalidServerUrl;
    let (scheme, remainder) = url
        .split_once("://")
        .ok_or_else(|| invalid("expected an HTTP or HTTPS address"))?;
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    if url.contains(['?', '#']) || authority.contains('@') {
        return Err(invalid(
            "credentials, query parameters and fragments are not allowed",
        ));
    }
    if authority.is_empty() || url.contains('\\') || url.chars().any(char::is_control) {
        return Err(invalid("invalid server address"));
    }
    let parsed = Url::parse(url).map_err(|_| invalid("invalid host or port"))?;
    let raw_host = if let Some(ipv6) = authority.strip_prefix('[') {
        ipv6.split_once(']').map_or("", |(host, _)| host)
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    if !parsed.has_host()
        || !(scheme.eq_ignore_ascii_case("https")
            || (scheme.eq_ignore_ascii_case("http")
                && (raw_host.eq_ignore_ascii_case("localhost")
                    || matches!(raw_host, "127.0.0.1" | "::1"))))
    {
        return Err(invalid("HTTPS is required outside localhost"));
    }
    if parsed.port() == Some(0) {
        return Err(invalid("port must be between 1 and 65535"));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

pub struct KnowledgeHttpClient {
    base: String,
    token: String,
    client: Client,
}

#[derive(Debug, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    #[serde(default)]
    pub api_version: u32,
    #[serde(default)]
    pub source_with_notes: bool,
    #[serde(default)]
    pub default_mode: String,
    #[serde(default)]
    pub processing_modes: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct TaskResponse {
    pub id: String,
    pub state: String,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default = "unknown_progress")]
    pub progress: i64,
    pub result: Option<Value>,
}

#[derive(Deserialize)]
struct UploadResponse {
    id: String,
}

fn unknown_progress() -> i64 {
    -1
}

impl KnowledgeHttpClient {
    pub fn new(server_url: &str, token: &str) -> Result<Self, KnowledgeError> {
        let base = validate_server_url(server_url)?;
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120));
        if base.starts_with("http://") {
            builder = builder.no_proxy();
        }
        Ok(Self {
            base,
            token: token.to_owned(),
            client: builder.build()?,
        })
    }

    pub async fn health(&self) -> Result<HealthResponse, KnowledgeError> {
        Ok(self
            .client
            .get(format!("{}/health", self.base))
            .bearer_auth(&self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    pub async fn poll(&self, id: &str) -> Result<TaskResponse, KnowledgeError> {
        let url = self.task_url(id)?;
        Ok(self
            .client
            .get(url)
            .bearer_auth(&self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    pub async fn cancel(&self, id: &str) -> Result<TaskResponse, KnowledgeError> {
        Ok(self
            .command(id, "cancel")?
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    pub async fn acknowledge(&self, id: &str) -> Result<(), KnowledgeError> {
        self.command(id, "ack")?.send().await?.error_for_status()?;
        Ok(())
    }

    pub async fn retry(&self, id: &str, unlimited: bool) -> Result<(), KnowledgeError> {
        self.command(id, "retry")?
            .query(&[("unlimited", if unlimited { "1" } else { "0" })])
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    fn command(&self, id: &str, action: &str) -> Result<RequestBuilder, KnowledgeError> {
        Ok(self
            .client
            .post(format!("{}/{action}", self.task_url(id)?))
            .bearer_auth(&self.token))
    }

    pub async fn upload(&self, task: &KnowledgeTask) -> Result<String, KnowledgeError> {
        let request = self.upload_request(task).await?;
        if task.kind != "text"
            && task
                .edited_body
                .as_ref()
                .is_some_and(|body| !body.is_empty())
            && !self.health().await?.source_with_notes
        {
            return Err(KnowledgeError::InvalidInput(
                "the server must support source_with_notes",
            ));
        }
        let response: UploadResponse = request.send().await?.error_for_status()?.json().await?;
        check_id(&response.id)?;
        Ok(response.id)
    }

    fn task_url(&self, id: &str) -> Result<String, KnowledgeError> {
        check_id(id)?;
        Ok(format!("{}/v1/tasks/{id}", self.base))
    }

    async fn upload_request(&self, task: &KnowledgeTask) -> Result<RequestBuilder, KnowledgeError> {
        // Stream the immutable queue copy with the same digest and fixed length
        // as the original v1 protocol, including across retries.
        let (body, size, digest) =
            if let Some(text) = task.edited_body.as_ref().filter(|_| task.kind == "text") {
                let mut checksum = source_hasher(&task.kind);
                checksum.update(text.as_bytes());
                (
                    reqwest::Body::from(text.clone()),
                    text.len() as u64,
                    format!("{:x}", checksum.finalize()),
                )
            } else {
                let file = tokio::fs::File::open(&task.path).await?;
                let len = file.metadata().await?.len();
                let stream = ReaderStream::with_capacity(file.take(len), 64 * 1024);
                (reqwest::Body::wrap_stream(stream), len, task.digest.clone())
            };
        if size > 256 * 1024 * 1024 {
            return Err(KnowledgeError::InvalidInput("source exceeds 256 MiB"));
        }
        let instructions = if task.interview_mode {
            format!("{}\n{}", crate::INTERVIEW_PROMPT, task.instructions)
                .chars()
                .take(1000)
                .collect()
        } else {
            task.instructions.clone()
        };
        let mut metadata = json!({"tags": task.user_tags, "instructions": instructions, "version": task.metadata_version});
        if let Some(notes) = task
            .edited_body
            .as_ref()
            .filter(|body| task.kind != "text" && !body.is_empty())
        {
            if notes.chars().count() > 6000 {
                return Err(KnowledgeError::InvalidInput(
                    "source notes exceed 6,000 characters",
                ));
            }
            metadata["notes"] = json!(notes);
        }
        let metadata = serde_json::to_vec(&metadata)?;
        if metadata.len() > 24_000 {
            return Err(KnowledgeError::InvalidInput(
                "upload metadata exceeds 24,000 bytes",
            ));
        }
        Ok(self
            .client
            .post(self.task_url(&task.id)?)
            .bearer_auth(&self.token)
            .query(&[
                ("kind", task.kind.as_str()),
                ("name", task.name.as_str()),
                ("digest", digest.as_str()),
                ("unlimited", if task.unlimited { "1" } else { "0" }),
                ("mode", task.processing_mode.as_str()),
            ])
            .header("X-Capture-Metadata", encode_metadata(&metadata))
            .header(reqwest::header::CONTENT_LENGTH, size)
            .body(body))
    }
}

fn check_id(id: &str) -> Result<(), KnowledgeError> {
    if !id
        .bytes()
        .all(|byte| byte == b'-' || byte.is_ascii_hexdigit())
        || Uuid::parse_str(id).is_err()
    {
        return Err(KnowledgeError::InvalidInput("invalid task UUID"));
    }
    Ok(())
}

fn encode_metadata(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        for (index, digit) in [
            first >> 2,
            ((first & 3) << 4) | (second >> 4),
            ((second & 15) << 2) | (third >> 6),
            third & 63,
        ]
        .into_iter()
        .enumerate()
        {
            encoded.push(if index > chunk.len() {
                '='
            } else {
                char::from(ALPHABET[usize::from(digit)])
            });
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_retries_restart_at_byte_zero_and_preserve_the_digest() {
        use std::io::Write;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let temp = crate::tests::TempDir::new();
        let path = temp.0.join("clip.mp4");
        let mut out = std::fs::File::create(&path).unwrap();
        for n in 0..32u8 {
            out.write_all(&[n; 65536]).unwrap();
        }
        out.write_all(b"tail").unwrap();
        drop(out);
        let mut store = crate::KnowledgeStore::open_queue(&temp.0.join("queue")).unwrap();
        let (task, _) = store.capture_file(&path, Default::default()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let id = task.id.clone();
        let digest = task.digest.clone();
        let server = tokio::spawn(async move {
            for status in ["503 Retry", "200 OK"] {
                let (mut connection, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(&mut connection);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut head).await.unwrap() > 0);
                }
                let size = 32 * 65536 + 4;
                assert!(
                    head.to_lowercase()
                        .contains(&format!("content-length: {size}\r\n"))
                );
                assert!(head.contains(&format!("digest={digest}")));
                let mut bytes = [0; 8192];
                let mut remaining = size;
                let mut hash = source_hasher("video");
                while remaining > 0 {
                    let n = remaining.min(bytes.len());
                    reader.read_exact(&mut bytes[..n]).await.unwrap();
                    hash.update(&bytes[..n]);
                    remaining -= n;
                }
                assert_eq!(format!("{:x}", hash.finalize()), digest);
                let data = json!({"id":id}).to_string();
                let message = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                    data.len()
                );
                connection.write_all(message.as_bytes()).await.unwrap();
            }
        });
        let client = KnowledgeHttpClient::new(&url, "test-token").unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            assert!(client.upload(&task).await.is_err());
            assert_eq!(client.upload(&task).await.unwrap(), task.id);
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn upload_request_uses_raw_body_and_v1_task_route() {
        let directory = crate::tests::TempDir::new();
        let mut store = crate::KnowledgeStore::open(&directory.0.join("knowledge.db")).unwrap();
        let task = store
            .enqueue_text("hello", Some("名字.txt"), &[], "")
            .unwrap();
        let client = KnowledgeHttpClient::new("http://localhost:8766", "token").unwrap();
        let request = client.upload_request(&task).await.unwrap().build().unwrap();
        assert_eq!(request.url().path(), format!("/v1/tasks/{}", task.id));
        let query: std::collections::HashMap<_, _> = request.url().query_pairs().collect();
        assert_eq!(query["kind"], "text");
        assert_eq!(query["name"], "名字.txt");
        assert_eq!(query["digest"], task.digest);
        assert_eq!(request.headers()["authorization"], "Bearer token");
        assert_eq!(request.headers()["content-length"], "5");
        assert_eq!(
            request.headers()["x-capture-metadata"],
            "eyJpbnN0cnVjdGlvbnMiOiIiLCJ0YWdzIjpbXSwidmVyc2lvbiI6MH0="
        );
        assert!(
            request.body().unwrap().as_bytes().is_none(),
            "the file body must be streamed"
        );
        let mut edited = task.clone();
        edited.edited_body = Some("你好".to_owned());
        let changed = client
            .upload_request(&edited)
            .await
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(changed.headers()["content-length"], "6");
        assert_eq!(
            changed.body().unwrap().as_bytes().unwrap(),
            "你好".as_bytes()
        );
        assert_ne!(request.url(), changed.url());
        std::fs::OpenOptions::new()
            .write(true)
            .open(&task.path)
            .unwrap()
            .set_len(256 * 1024 * 1024 + 1)
            .unwrap();
        assert!(client.upload_request(&task).await.is_err());
        assert!(client.task_url("../health").is_err());
        for (bytes, base64) in [(b"f".as_slice(), "Zg=="), (b"fo", "Zm8="), (b"foo", "Zm9v")] {
            assert_eq!(encode_metadata(bytes), base64);
        }
    }
}
