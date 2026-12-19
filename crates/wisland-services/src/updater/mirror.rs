use super::{
    AGENT, MIN_BINARY_BYTES, UpdateInfo, UpdateStatus, check_github_release, is_newer_version,
    parse_semver,
};
use std::time::Duration;

use reqwest::Url;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;

const OFFICIAL: &str = "qianlangzi/wisland-rs";
const PUBLIC_KEY: &str = "334e53a294afb2a5f3463af799a11095e167221a36696899f15187d068c9587e";
const INVALID: &str = "镜像更新清单无效";

#[derive(Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    product: String,
    version: String,
    sha256: String,
    size: u64,
}

fn decode_hex<const N: usize>(s: &str) -> Result<[u8; N], String> {
    if s.len() != 2 * N || !s.is_ascii() {
        return Err(INVALID.into());
    }
    let mut bytes = [0; N];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| INVALID)?;
    }
    Ok(bytes)
}

fn verified_release(
    bytes: &[u8],
    base: &str,
    current: &str,
    public: &[u8],
) -> Result<UpdateStatus, String> {
    let signed: Envelope = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    UnparsedPublicKey::new(&ED25519, public)
        .verify(
            signed.payload.as_bytes(),
            &decode_hex::<64>(&signed.signature)?,
        )
        .map_err(|_| "镜像更新清单签名不匹配")?;
    let m: Manifest = serde_json::from_str(&signed.payload).map_err(|_| INVALID)?;
    let (x, y, z) = parse_semver(&m.version).ok_or(INVALID)?;
    if m.schema != 1
        || m.product != "wisland-windows-x64"
        || m.version != format!("v{x}.{y}.{z}")
        || !(MIN_BINARY_BYTES..=128 * 1024 * 1024).contains(&m.size)
        || m.sha256.len() != 64
        || !m.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(INVALID.into());
    }
    if !is_newer_version(current, &m.version) {
        return Ok(UpdateStatus::UpToDate(current.into()));
    }
    // Derive all paths locally. A manifest cannot redirect to a different host.
    let download_url = format!("{base}/releases/{}/wisland-app.exe", m.version);
    Ok(UpdateStatus::Available(UpdateInfo {
        url: download_url.clone(),
        version: m.version,
        download_url,
        alternate_url: None,
        size: Some(m.size),
        sha256: Some(m.sha256.to_ascii_lowercase()),
        notes: String::new(),
    }))
}

async fn check_mirror(base: &str, current: &str) -> Result<UpdateStatus, String> {
    let base = base.trim().trim_end_matches('/');
    let url = Url::parse(base).map_err(|_| INVALID)?;
    if !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (url.scheme() != "https" && base != "http://8.160.161.158/wisland")
    {
        return Err("请使用官方镜像或 HTTPS 镜像地址".into());
    }
    let mut response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .user_agent(AGENT)
        .build()
        .map_err(|_| INVALID)?
        .get(format!("{base}/latest.json"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("镜像检查失败：{}", e.without_url()))?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| INVALID)? {
        if bytes.len() + chunk.len() > 16 * 1024 {
            return Err(INVALID.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    verified_release(&bytes, base, current, &decode_hex::<32>(PUBLIC_KEY)?)
}

type Check = Result<UpdateStatus, String>;

fn reconcile(mirror: Check, github: Check) -> Check {
    use UpdateStatus::{Available, UpToDate};
    match (mirror, github) {
        (Ok(Available(mut m)), Ok(Available(g))) => {
            if is_newer_version(&m.version, &g.version) {
                return Ok(Available(g));
            }
            // Never race a different version or mix distinct artifacts under a reused tag.
            if m.version == g.version
                && (g.sha256.is_none() || m.sha256 == g.sha256)
                && (g.size.is_none() || m.size == g.size)
            {
                m.alternate_url = Some(g.download_url);
                m.notes = g.notes;
                m.url = g.url;
            }
            Ok(Available(m))
        }
        (Ok(Available(info)), _) | (_, Ok(Available(info))) => Ok(Available(info)),
        (Ok(UpToDate(v)), _) | (_, Ok(UpToDate(v))) => Ok(UpToDate(v)),
        (Err(a), Err(b)) => Err(format!("{a}，{b}")),
    }
}

/// Query independently. Don't let a stalled service hold up a confirmed new release.
pub async fn check_release(repo: &str, mirror: &str, current: &str) -> Check {
    let repo = repo.trim().trim_matches('/');
    if mirror.trim().is_empty() || (!repo.is_empty() && !repo.eq_ignore_ascii_case(OFFICIAL)) {
        if repo.is_empty() {
            return Err("已关闭更新源".into());
        }
        return check_github_release(repo, current).await;
    }
    if repo.is_empty() {
        return check_mirror(mirror, current).await;
    }
    let host = check_mirror(mirror, current);
    let github = check_github_release(repo, current);
    tokio::pin!(host, github);
    let grace = |result: &Check| match result {
        Ok(UpdateStatus::Available(_)) => Duration::from_millis(1200),
        _ => Duration::from_secs(4),
    };
    tokio::select! {
        m = &mut host => {
            let g = tokio::time::timeout(grace(&m),github).await.unwrap_or_else(|_|Err("GitHub 检查超时".into()));
            reconcile(m,g)
        }
        g = &mut github => {
            let m = tokio::time::timeout(grace(&g),host).await.unwrap_or_else(|_|Err("镜像检查超时".into()));
            reconcile(m,g)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    fn envelope() -> (serde_json::Value, Vec<u8>) {
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let payload = json!({"schema":1,"product":"wisland-windows-x64","version":"v0.1.6",
            "size":2000000,"sha256":"bf".repeat(32)})
        .to_string();
        let signature = super::super::hex_lower(key.sign(payload.as_bytes()).as_ref());
        (
            json!({"payload":payload,"signature":signature}),
            key.public_key().as_ref().to_vec(),
        )
    }

    #[test]
    fn signed_metadata_cannot_be_modified_or_downgrade() {
        let (mut body, key) = envelope();
        let parse = |b: &serde_json::Value, v| {
            verified_release(b.to_string().as_bytes(), "https://example.org", v, &key)
        };
        assert!(matches!(
            parse(&body, "0.1.5"),
            Ok(UpdateStatus::Available(_))
        ));
        assert!(matches!(
            parse(&body, "0.1.7"),
            Ok(UpdateStatus::UpToDate(_))
        ));
        body["payload"] = json!(body["payload"].as_str().unwrap().replace("0.1.6", "9.9.9"));
        assert!(parse(&body, "0.1.5").is_err());
    }

    #[test]
    fn only_identical_releases_race_and_either_source_can_fail() {
        use UpdateStatus::Available;
        let (body, key) = envelope();
        let Ok(Available(m)) = verified_release(
            body.to_string().as_bytes(),
            "https://example.org",
            "0.1.4",
            &key,
        ) else {
            panic!()
        };
        let mut g = m.clone();
        g.download_url = "https://github.com/asset".into();
        let resolve =
            |g: UpdateInfo| match reconcile(Ok(Available(m.clone())), Ok(Available(g))).unwrap() {
                Available(i) => i,
                _ => panic!(),
            };
        assert_eq!(
            resolve(g.clone()).alternate_url,
            Some(g.download_url.clone())
        );
        g.sha256 = Some("ab".repeat(32));
        assert_eq!(resolve(g.clone()), m);
        g.version = "v0.1.5".into();
        assert_eq!(resolve(g.clone()), m);
        g.version = "v0.1.7".into();
        assert_eq!(resolve(g.clone()), g);
        assert_eq!(
            reconcile(Err("offline".into()), Ok(Available(g.clone()))),
            Ok(Available(g))
        );
        assert_eq!(
            reconcile(Ok(Available(m.clone())), Err("offline".into())),
            Ok(Available(m))
        );
    }
}
