use super::{
    AGENT, Digest, File, MIN_BINARY_BYTES, Path, PathBuf, Sha256, UpdateInfo, Write, fs, hex_lower,
    staging_paths,
};
use reqwest::{Client, Response};
use std::time::{Duration, Instant};

const SAMPLE: usize = 128 * 1024;
const MAX_SIZE: u64 = 128 * 1024 * 1024;

struct Stream {
    response: Response,
    prefix: Vec<u8>,
    content_length: Option<u64>,
}

fn label(url: &str) -> &'static str {
    if url.starts_with("https://github.com/") {
        "GitHub"
    } else {
        "服务器"
    }
}

async fn start(client: &Client, url: &str, info: &UpdateInfo) -> Result<Stream, String> {
    if url.starts_with("http://") && (info.sha256.is_none() || info.size.is_none()) {
        return Err("缺少镜像校验信息".into());
    }
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let content_length = response.content_length();
    if let Some(len) = content_length
        && (!(MIN_BINARY_BYTES..=MAX_SIZE).contains(&len) || info.size.is_some_and(|n| n != len))
    {
        return Err("文件大小不匹配".into());
    }
    let mut prefix = Vec::with_capacity(SAMPLE);
    while prefix.len() < SAMPLE {
        let chunk = response
            .chunk()
            .await
            .map_err(|_| "测速时下载中断")?
            .ok_or("文件不完整")?;
        prefix.extend_from_slice(&chunk);
        if prefix.len() >= 2 && !prefix.starts_with(b"MZ") {
            return Err("不是 Windows 程序".into());
        }
    }
    Ok(Stream {
        response,
        prefix,
        content_length,
    })
}

// Race actual bytes including connection setup. Continue on the winning response,
// dropping the slower request without downloading a complete second executable.
async fn fastest<'a>(
    client: &Client,
    info: &'a UpdateInfo,
) -> Result<(&'a str, Stream, Option<&'a str>), String> {
    let a = info.download_url.as_str();
    let Some(b) = info.alternate_url.as_deref() else {
        return start(client, a, info).await.map(|s| (a, s, None));
    };
    let first = start(client, a, info);
    let second = start(client, b, info);
    tokio::pin!(first, second);
    tokio::select! {
        result = &mut first => match result {
            Ok(s) => Ok((a,s,Some(b))),
            Err(e) => second.await.map(|s|(b,s,None)).map_err(|other|format!("{e}，{other}")),
        },
        result = &mut second => match result {
            Ok(s) => Ok((b,s,Some(a))),
            Err(e) => first.await.map(|s|(a,s,None)).map_err(|other|format!("{other}，{e}")),
        }
    }
}

async fn save(
    mut stream: Stream,
    file: &mut File,
    info: &UpdateInfo,
    source: &'static str,
    report: &mut impl FnMut(&'static str, u64, Option<u64>),
) -> Result<(), String> {
    let total = info.size.or(stream.content_length);
    let mut hasher = Sha256::new();
    let mut downloaded = 0;
    let mut last = None;
    let mut chunk = stream.prefix;
    loop {
        downloaded += chunk.len() as u64;
        if downloaded > total.unwrap_or(MAX_SIZE).min(MAX_SIZE) {
            return Err("文件超出预期大小".into());
        }
        file.write_all(&chunk)
            .map_err(|e| format!("写入失败：{e}"))?;
        hasher.update(&chunk);
        if last.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(100)) {
            last = Some(Instant::now());
            report(source, downloaded, total);
        }
        let Some(next) = stream.response.chunk().await.map_err(|_| "下载中断")? else {
            break;
        };
        chunk.clear();
        chunk.extend_from_slice(&next);
    }
    if downloaded < MIN_BINARY_BYTES || total.is_some_and(|n| n != downloaded) {
        return Err("更新文件不完整".into());
    }
    if let Some(expected) = &info.sha256
        && !hex_lower(&hasher.finalize()).eq_ignore_ascii_case(expected)
    {
        return Err("SHA-256 校验失败".into());
    }
    file.sync_all().map_err(|e| format!("写入失败：{e}"))?;
    report(source, downloaded, Some(downloaded));
    Ok(())
}

async fn transfer(
    client: &Client,
    info: &UpdateInfo,
    path: &Path,
    mut report: impl FnMut(&'static str, u64, Option<u64>),
) -> Result<(), String> {
    let (mut url, mut stream, mut alternate) = fastest(client, info)
        .await
        .map_err(|e| format!("连接更新源失败：{e}"))?;
    loop {
        let mut file = File::create(path).map_err(|e| format!("无法创建更新文件：{e}"))?;
        let result = save(stream, &mut file, info, label(url), &mut report).await;
        drop(file);
        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                let _ = fs::remove_file(path);
                let Some(backup) = alternate.take() else {
                    return Err(format!("{}下载失败：{error}", label(url)));
                };
                tracing::warn!(source=label(url),%error,"retrying update on other source");
                url = backup;
                report(label(url), 0, info.size);
                stream = start(client, url, info)
                    .await
                    .map_err(|e| format!("备用源失败：{e}"))?;
            }
        }
    }
}

pub async fn download_with_source(
    info: &UpdateInfo,
    report: impl FnMut(&'static str, u64, Option<u64>),
) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径：{e}"))?;
    let (path, _) = staging_paths(&exe);
    let client = Client::builder()
        .user_agent(AGENT)
        .timeout(Duration::from_secs(300))
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5
                || attempt.url().scheme() != "https"
                || attempt.previous().iter().any(|url| url.scheme() != "https")
            {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|_| "初始化下载客户端失败")?;
    transfer(&client, info, &path, report).await?;
    Ok(path)
}

pub async fn download_and_stage_update(
    info: &UpdateInfo,
    mut report: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    download_with_source(info, |_, done, total| report(done, total)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn binary() -> Vec<u8> {
        let mut bytes = vec![42; MIN_BINARY_BYTES as usize];
        bytes[..2].copy_from_slice(b"MZ");
        bytes
    }

    async fn serve(delay_ms: u64, corrupt: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _ = socket.read(&mut [0; 2048]).await;
                    let mut bytes = binary();
                    if corrupt {
                        bytes[SAMPLE + 5] ^= 1;
                    }
                    let headers = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = socket.write_all(headers.as_bytes()).await;
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let _ = socket.write_all(&bytes).await;
                });
            }
        });
        url
    }

    fn info(first: String, second: Option<String>) -> UpdateInfo {
        UpdateInfo {
            version: "v1.0.0".into(),
            url: String::new(),
            download_url: first,
            alternate_url: second,
            sha256: Some(hex_lower(&Sha256::digest(binary()))),
            size: Some(MIN_BINARY_BYTES),
            notes: String::new(),
        }
    }

    #[tokio::test]
    async fn prefers_the_first_real_payload_not_the_first_header() {
        let slow = serve(350, false).await;
        let fast = serve(5, false).await;
        let client = Client::builder().no_proxy().build().unwrap();
        for sources in [
            info(slow.clone(), Some(fast.clone())),
            info(fast.clone(), Some(slow.clone())),
        ] {
            let (winner, stream, backup) = fastest(&client, &sources).await.unwrap();
            assert_eq!(winner, fast);
            assert!(stream.prefix.len() >= SAMPLE);
            assert_eq!(backup, Some(slow.as_str()));
        }
    }

    #[tokio::test]
    async fn corrupt_winner_is_removed_and_backup_is_verified() {
        let client = Client::builder().no_proxy().build().unwrap();
        let path =
            std::env::temp_dir().join(format!("wisland-transfer-{}.new", std::process::id()));
        let bad = serve(0, true).await;
        let good = serve(300, false).await;
        let mut retried = false;
        transfer(&client, &info(bad.clone(), Some(good)), &path, |_, n, _| {
            retried |= n == 0
        })
        .await
        .unwrap();
        assert!(retried);
        assert_eq!(fs::read(&path).unwrap(), binary());
        fs::remove_file(&path).unwrap();
        let err = transfer(&client, &info(bad, None), &path, |_, _, _| {})
            .await
            .unwrap_err();
        assert!(err.contains("SHA-256") && !path.exists());
    }

    #[tokio::test]
    async fn download_succeeds_when_manifest_omits_size_after_prefix_probe() {
        let client = Client::builder().no_proxy().build().unwrap();
        let path = std::env::temp_dir().join(format!(
            "wisland-transfer-nosize-{}.new",
            std::process::id()
        ));
        let url = serve(0, false).await;
        // Simulate an HTTPS fallback where `start` pre-reads `SAMPLE` bytes and
        // `save` runs with `info.size == None` (e.g. GitHub `/releases/latest` redirect).
        let stream = start(&client, &url, &info(url.clone(), None)).await.unwrap();
        let meta = UpdateInfo {
            version: "v1.0.0".into(),
            url: String::new(),
            download_url: url,
            alternate_url: None,
            sha256: None,
            size: None,
            notes: String::new(),
        };
        let mut file = File::create(&path).unwrap();
        save(stream, &mut file, &meta, "GitHub", &mut |_, _, _| {})
            .await
            .unwrap();
        drop(file);
        assert_eq!(fs::read(&path).unwrap(), binary());
        fs::remove_file(&path).unwrap();
    }

    #[tokio::test]
    #[ignore = "requires the live signed Wisland mirror"]
    async fn live_mirror_download_verifies_without_installing() {
        use crate::updater::{UpdateStatus, check_release};
        let cfg = wisland_core::config::Config::default();
        let base = cfg.get_str("updates.mirror_url").unwrap();
        let UpdateStatus::Available(release) = check_release("", base, "0.1.5").await.unwrap()
        else {
            panic!("no published mirror release");
        };
        let started = Instant::now();
        let path = download_and_stage_update(&release, |_, _| {})
            .await
            .unwrap();
        let size = fs::metadata(&path).unwrap().len();
        fs::remove_file(path).unwrap();
        assert_eq!(Some(size), release.size);
        println!(
            "verified {} bytes of {} in {:?}",
            size,
            release.version,
            started.elapsed()
        );
        assert!(matches!(
            check_release("", base, &release.version).await.unwrap(),
            UpdateStatus::UpToDate(_)
        ));
    }
}
