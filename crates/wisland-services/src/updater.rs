use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use sha2::{Digest, Sha256};

const EXPECTED_ASSET_NAME: &str = "wisland-app.exe";
const MIN_BINARY_BYTES: u64 = 1_000_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    pub download_url: String,
    pub sha256: Option<String>,
    pub size: Option<u64>,
    pub notes: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateStatus {
    UpToDate(String),
    Available(UpdateInfo),
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?
        .trim();
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

pub fn validate_github_repo(repo: &str) -> Result<&str, String> {
    let trimmed = repo.trim().trim_matches('/');
    let mut parts = trimmed.split('/');
    let owner = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    if owner.is_empty()
        || name.is_empty()
        || parts.next().is_some()
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("请在设置中填写有效的 GitHub 仓库（格式：owner/repo）".into());
    }
    Ok(trimmed)
}

fn tag_from_release_url(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("/releases/tag/")?;
    let tag = rest
        .split(['?', '#', '/'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(tag.to_owned())
}

fn fallback_asset_url(repo: &str, tag: &str) -> String {
    format!("https://github.com/{repo}/releases/download/{tag}/{EXPECTED_ASSET_NAME}")
}

fn extract_exe_asset(body: &Value) -> Option<(String, Option<String>, Option<u64>)> {
    let assets = body.get("assets")?.as_array()?;
    let pick = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(EXPECTED_ASSET_NAME))
        })
        .or_else(|| {
            assets.iter().find(|a| {
                a.get("name").and_then(Value::as_str).is_some_and(|n| {
                    let lower = n.to_ascii_lowercase();
                    lower.ends_with(".exe") && !lower.contains("setup")
                })
            })
        })?;
    let url = pick
        .get("browser_download_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("https://"))?
        .to_owned();
    let sha256 = pick
        .get("digest")
        .and_then(Value::as_str)
        .and_then(|d| d.trim().strip_prefix("sha256:"))
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    let size = pick.get("size").and_then(Value::as_u64);
    Some((url, sha256, size))
}

async fn check_github_release_redirect(repo: &str) -> Result<(String, String), String> {
    let url = format!("https://github.com/{repo}/releases/latest");
    let resp = crate::shared_http_client()
        .get(&url)
        .header("User-Agent", concat!("wisland/", env!("CARGO_PKG_VERSION")))
        .send()
        .await
        .map_err(|e| format!("检查更新失败：{}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("更新源返回 HTTP {}", resp.status().as_u16()));
    }
    let final_url = resp.url().as_str().to_owned();
    let tag = tag_from_release_url(&final_url)
        .ok_or_else(|| "未找到已发布的版本标签".to_owned())?;
    Ok((tag, final_url))
}

pub async fn check_github_release(
    repo: &str,
    current_version: &str,
) -> Result<UpdateStatus, String> {
    let repo = validate_github_repo(repo)?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let api_result = crate::shared_http_client()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", concat!("wisland/", env!("CARGO_PKG_VERSION")))
        .send()
        .await;
    let (tag, html_url, download_url, sha256, size, notes) = match api_result {
        Ok(resp) if resp.status().is_success() => {
            let body: Value = resp
                .json()
                .await
                .map_err(|e| format!("解析更新信息失败：{e}"))?;
            let tag = body
                .get("tag_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "未找到发布版本号".to_owned())?
                .to_owned();
            let html_url = body
                .get("html_url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| s.starts_with("https://"))
                .unwrap_or("https://github.com")
                .to_owned();
            let (dl, sha, sz) = extract_exe_asset(&body)
                .unwrap_or_else(|| (fallback_asset_url(repo, &tag), None, None));
            let notes = body
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .chars()
                .take(240)
                .collect();
            (tag, html_url, dl, sha, sz, notes)
        }
        Ok(resp) if matches!(resp.status().as_u16(), 403 | 429) => {
            // GitHub anonymous API rate limit (60 req/hr per shared proxy IP):
            // fall back to the web `/releases/latest` redirect which has no API quota.
            let (tag, html_url) = check_github_release_redirect(repo).await?;
            let dl = fallback_asset_url(repo, &tag);
            (tag, html_url, dl, None, None, String::new())
        }
        Ok(resp) => {
            return Err(format!("更新源返回 HTTP {}", resp.status().as_u16()));
        }
        Err(_) => {
            let (tag, html_url) = check_github_release_redirect(repo).await?;
            let dl = fallback_asset_url(repo, &tag);
            (tag, html_url, dl, None, None, String::new())
        }
    };

    if is_newer_version(current_version, &tag) {
        Ok(UpdateStatus::Available(UpdateInfo {
            version: tag,
            url: html_url,
            download_url,
            sha256,
            size,
            notes,
        }))
    } else {
        Ok(UpdateStatus::UpToDate(current_version.to_owned()))
    }
}

fn staging_paths(current_exe: &Path) -> (PathBuf, PathBuf) {
    let mut new_os = current_exe.as_os_str().to_os_string();
    new_os.push(".new");
    let mut old_os = current_exe.as_os_str().to_os_string();
    old_os.push(".old");
    (PathBuf::from(new_os), PathBuf::from(old_os))
}

/// Removes leftover `.old` / `.new` update files beside the current executable.
/// Called at startup after any previous self-update restart so no stale binary remains.
pub fn cleanup_old_update_artifacts() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let (new_path, old_path) = staging_paths(&exe);
    for path in [old_path, new_path] {
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Downloads the updated binary to `<current_exe>.new`, streams progress, and validates
/// PE header (`MZ`), minimum size, and optional SHA-256 digest before returning the staged path.
pub async fn download_and_stage_update<F>(
    info: &UpdateInfo,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, Option<u64>),
{
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("无法定位当前程序路径：{e}"))?;
    let (staged_path, _) = staging_paths(&current_exe);

    let mut file = File::create(&staged_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            "当前安装目录无写入权限，请以管理员身份运行或手动替换更新".to_owned()
        } else {
            format!("创建更新临时文件失败：{e}")
        }
    })?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("初始化下载客户端失败：{e}"))?;

    let mut resp = client
        .get(&info.download_url)
        .header("User-Agent", concat!("wisland/", env!("CARGO_PKG_VERSION")))
        .send()
        .await
        .map_err(|e| {
            let _ = fs::remove_file(&staged_path);
            format!("下载更新失败：{}", e.without_url())
        })?;

    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let _ = fs::remove_file(&staged_path);
        return Err(format!("下载更新包失败（HTTP {code}）"));
    }

    let total = resp.content_length().or(info.size);
    let mut downloaded: u64 = 0;
    let mut hasher = Sha256::new();
    let mut header = [0u8; 2];
    let mut header_len = 0usize;
    let mut last_report = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap_or_else(std::time::Instant::now);

    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        let _ = fs::remove_file(&staged_path);
        format!("下载中断：{}", e.without_url())
    })? {
        if header_len < 2 {
            let take = (2 - header_len).min(chunk.len());
            header[header_len..header_len + take].copy_from_slice(&chunk[..take]);
            header_len += take;
        }
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(|e| {
            let _ = fs::remove_file(&staged_path);
            format!("写入更新文件失败：{e}")
        })?;
        downloaded += chunk.len() as u64;
        if last_report.elapsed() >= std::time::Duration::from_millis(80)
            || total.is_some_and(|t| downloaded >= t)
        {
            last_report = std::time::Instant::now();
            on_progress(downloaded, total);
        }
    }
    file.flush().map_err(|e| {
        let _ = fs::remove_file(&staged_path);
        format!("写入更新文件失败：{e}")
    })?;
    drop(file);

    if downloaded < MIN_BINARY_BYTES || header_len < 2 || &header != b"MZ" {
        let _ = fs::remove_file(&staged_path);
        return Err("下载的文件不是有效的可执行程序，已取消更新".into());
    }

    if let Some(expected) = &info.sha256 {
        let actual = hex_lower(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&staged_path);
            return Err("更新包 SHA-256 校验失败，已自动清理并取消更新".into());
        }
    }

    Ok(staged_path)
}

/// Atomically swaps `<current_exe>` with `staged_path` (renaming the running exe to `.old`,
/// which Windows permits) and spawns the new binary with `--wait-pid <pid>` so it cleanly
/// takes over and deletes `.old` on startup. Rolls back if any step fails.
pub fn apply_staged_update(staged_path: &Path) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("无法定位当前程序路径：{e}"))?;
    let (_, old_path) = staging_paths(&current_exe);

    if old_path.exists() {
        let _ = fs::remove_file(&old_path);
    }

    fs::rename(&current_exe, &old_path)
        .map_err(|e| format!("备份旧版本失败：{e}"))?;

    if let Err(err) = fs::rename(staged_path, &current_exe) {
        let _ = fs::rename(&old_path, &current_exe);
        return Err(format!("替换新版本失败：{err}"));
    }

    let mut cmd = Command::new(&current_exe);
    cmd.arg("--wait-pid").arg(std::process::id().to_string());
    if let Ok(cwd) = std::env::current_dir() {
        cmd.current_dir(cwd);
    }
    if let Err(err) = cmd.spawn() {
        let _ = fs::rename(&current_exe, staged_path);
        let _ = fs::rename(&old_path, &current_exe);
        return Err(format!("启动新版本失败：{err}"));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("1.2.9", "1.10.0"));
        assert!(!is_newer_version("0.2.0", "v0.2.0"));
        assert!(!is_newer_version("0.2.1", "v0.2.0"));
    }

    #[test]
    fn validates_github_repo_slug() {
        assert_eq!(
            validate_github_repo("owner/wisland-rs").unwrap(),
            "owner/wisland-rs"
        );
        assert!(validate_github_repo("").is_err());
        assert!(validate_github_repo("https://github.com/a/b").is_err());
        assert!(validate_github_repo("onlyowner").is_err());
    }

    #[test]
    fn extracts_tag_from_github_release_redirect_url() {
        assert_eq!(
            tag_from_release_url("https://github.com/qianlangzi/wisland-rs/releases/tag/v0.1.1"),
            Some("v0.1.1".to_owned())
        );
        assert_eq!(
            tag_from_release_url(
                "https://github.com/qianlangzi/wisland-rs/releases/tag/v1.2.3?foo=bar"
            ),
            Some("v1.2.3".to_owned())
        );
        assert_eq!(
            tag_from_release_url("https://github.com/qianlangzi/wisland-rs/releases"),
            None
        );
    }

    #[test]
    fn extracts_exe_asset_and_sha256_from_release_json() {
        let body = serde_json::json!({
            "assets": [
                {
                    "name": "wisland-rs-v0.1.3-windows-x86_64.zip",
                    "browser_download_url": "https://github.com/qianlangzi/wisland-rs/releases/download/v0.1.3/wisland-rs-v0.1.3-windows-x86_64.zip",
                    "size": 7374612
                },
                {
                    "name": "wisland-app.exe",
                    "browser_download_url": "https://github.com/qianlangzi/wisland-rs/releases/download/v0.1.3/wisland-app.exe",
                    "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                    "size": 17827840
                }
            ]
        });
        let (url, sha, size) = extract_exe_asset(&body).expect("exe asset");
        assert!(url.ends_with("/wisland-app.exe"));
        assert_eq!(
            sha.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(size, Some(17827840));
    }

    #[test]
    fn staging_paths_append_new_and_old_suffixes() {
        let (new_p, old_p) = staging_paths(Path::new(r"D:\Wisland\wisland-app.exe"));
        assert_eq!(new_p, PathBuf::from(r"D:\Wisland\wisland-app.exe.new"));
        assert_eq!(old_p, PathBuf::from(r"D:\Wisland\wisland-app.exe.old"));
    }
}
