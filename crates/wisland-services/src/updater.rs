use serde_json::Value;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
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

pub async fn check_github_release(
    repo: &str,
    current_version: &str,
) -> Result<UpdateStatus, String> {
    let repo = validate_github_repo(repo)?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = crate::shared_http_client()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", concat!("wisland/", env!("CARGO_PKG_VERSION")))
        .send()
        .await
        .map_err(|e| format!("检查更新失败：{}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("更新源返回 HTTP {}", resp.status().as_u16()));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析更新信息失败：{e}"))?;
    let tag = body
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "未找到发布版本号".to_owned())?;
    let html_url = body
        .get("html_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("https://"))
        .unwrap_or("https://github.com")
        .to_owned();
    let notes = body
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(240)
        .collect();

    if is_newer_version(current_version, tag) {
        Ok(UpdateStatus::Available(UpdateInfo {
            version: tag.to_owned(),
            url: html_url,
            notes,
        }))
    } else {
        Ok(UpdateStatus::UpToDate(current_version.to_owned()))
    }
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
        assert_eq!(validate_github_repo("owner/wisland-rs").unwrap(), "owner/wisland-rs");
        assert!(validate_github_repo("").is_err());
        assert!(validate_github_repo("https://github.com/a/b").is_err());
        assert!(validate_github_repo("onlyowner").is_err());
    }
}
