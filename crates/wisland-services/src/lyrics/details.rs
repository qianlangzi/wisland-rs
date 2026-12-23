use super::{
    LyricsService, Source, TrackKey, json, match_rank, match_rank_relaxed, normalized,
    search_kugou, search_qq, seconds,
};
use reqwest::{Client, Url};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

#[derive(Default, Clone)]
pub struct TrackDetails {
    pub duration_s: f64,
    pub cover: Option<Arc<[u8]>>,
    picture: Option<Url>,
}

impl LyricsService {
    /// Use the configured music catalogs only when the player lacks these fields.
    /// Queries enabled sources concurrently (NetEase, QQ Music, KuGou, LRCLIB)
    /// so duration and artwork still resolve when one provider is unavailable.
    pub async fn player_details(&self, key: &TrackKey, need_cover: bool) -> Option<TrackDetails> {
        if key.title.is_empty() || key.artist.is_empty() || self.sources.is_empty() {
            return None;
        }
        let cached = self.details.lock().ok()?.get(key);
        let mut details = match cached {
            Some(hit) => hit,
            None => {
                let (duration_s, picture) = self.lookup_details(key).await?;
                TrackDetails {
                    duration_s,
                    picture,
                    cover: None,
                }
            }
        };
        if need_cover
            && details.cover.is_none()
            && let Some(url) = details.picture.clone()
        {
            details.cover = self.album_picture(url).await;
        }
        self.details
            .lock()
            .ok()?
            .insert(key.clone(), details.clone());
        Some(details)
    }

    async fn lookup_details(&self, key: &TrackKey) -> Option<(f64, Option<Url>)> {
        let mut set = tokio::task::JoinSet::new();
        for (priority, &source) in self.sources.iter().enumerate() {
            if matches!(source, Source::Custom) {
                continue;
            }
            let client = self.client.clone();
            let key = key.clone();
            set.spawn(async move {
                let found = match source {
                    Source::Netease => lookup_netease_details(&client, &key).await,
                    Source::Qq => lookup_qq_details(&client, &key).await,
                    Source::Kugou => lookup_kugou_details(&client, &key).await,
                    Source::Lrclib => lookup_lrclib_details(&client, &key).await,
                    Source::Custom => None,
                };
                (priority, found)
            });
        }

        // Prefer results with both duration and artwork; among ties, prefer
        // earlier sources in user configuration order.
        const GRACE: Duration = Duration::from_millis(600);
        let mut best: Option<(bool, usize, f64, Option<Url>)> = None;
        let mut deadline: Option<tokio::time::Instant> = None;

        loop {
            let next = match deadline {
                Some(at) => match tokio::time::timeout_at(at, set.join_next()).await {
                    Ok(Some(res)) => res,
                    Ok(None) | Err(_) => break,
                },
                None => match set.join_next().await {
                    Some(res) => res,
                    None => break,
                },
            };
            let Ok((priority, Some((duration, picture)))) = next else {
                continue;
            };
            let missing_pic = picture.is_none();
            let better = best.as_ref().is_none_or(|(best_no_pic, best_pri, _, _)| {
                (missing_pic, priority) < (*best_no_pic, *best_pri)
            });
            if better {
                best = Some((missing_pic, priority, duration, picture));
                if !missing_pic && priority == 0 {
                    break;
                }
                if deadline.is_none() {
                    deadline = Some(tokio::time::Instant::now() + GRACE);
                }
            }
        }
        set.abort_all();
        best.map(|(_, _, duration, picture)| (duration, picture))
    }

    async fn album_picture(&self, url: Url) -> Option<Arc<[u8]>> {
        const LIMIT: usize = 2 * 1024 * 1024;
        let mut response = self
            .client
            .get(url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        if response
            .content_length()
            .is_some_and(|len| len > LIMIT as u64)
            || !response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)?
                .to_str()
                .ok()?
                .starts_with("image/")
        {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > LIMIT {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        (!bytes.is_empty()).then(|| bytes.into())
    }
}

async fn lookup_netease_details(client: &Client, key: &TrackKey) -> Option<(f64, Option<Url>)> {
    let keyword = format!("{} {}", key.title, key.artist);
    let result = json(
        client
            .get("https://music.163.com/api/cloudsearch/pc")
            .header(reqwest::header::REFERER, "https://music.163.com/")
            .query(&[("s", keyword.as_str()), ("type", "1"), ("limit", "8")]),
    )
    .await?;
    select_song(&result, key)
}

async fn lookup_qq_details(client: &Client, key: &TrackKey) -> Option<(f64, Option<Url>)> {
    let result = search_qq(client, &key.title, &key.artist).await?;
    select_qq_song(&result, key)
}

async fn lookup_kugou_details(client: &Client, key: &TrackKey) -> Option<(f64, Option<Url>)> {
    let result = search_kugou(client, &key.title, &key.artist).await?;
    let list = result["candidates"].as_array()?;
    let pick = |relaxed: bool| {
        list.iter()
            .filter_map(|item| {
                let name = item["song"].as_str()?;
                let singer = item["singer"].as_str()?;
                let duration = seconds(&item["duration"], true);
                if !(1.0..=86400.0).contains(&duration) {
                    return None;
                }
                let rank = if relaxed {
                    match_rank_relaxed(&key.title, &key.artist, key.duration as f64, name, singer, duration)?
                } else {
                    let (version, diff) = match_rank(&key.title, &key.artist, key.duration as f64, name, singer, duration)?;
                    if version {
                        return None;
                    }
                    (0, diff)
                };
                Some((rank, (duration, None)))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, d)| d)
    };
    pick(false).or_else(|| pick(true))
}

async fn lookup_lrclib_details(client: &Client, key: &TrackKey) -> Option<(f64, Option<Url>)> {
    let params = [
        ("track_name", key.title.as_str()),
        ("artist_name", key.artist.as_str()),
    ];
    let items = json(
        client
            .get("https://lrclib.net/api/search")
            .query(&params),
    )
    .await?;
    let list = items.as_array()?;
    let pick = |relaxed: bool| {
        list.iter()
            .filter_map(|item| {
                let name = item["trackName"].as_str()?;
                let singer = item["artistName"].as_str()?;
                let duration = seconds(&item["duration"], false);
                if !(1.0..=86400.0).contains(&duration) {
                    return None;
                }
                let rank = if relaxed {
                    match_rank_relaxed(&key.title, &key.artist, key.duration as f64, name, singer, duration)?
                } else {
                    let (version, diff) = match_rank(&key.title, &key.artist, key.duration as f64, name, singer, duration)?;
                    if version {
                        return None;
                    }
                    (0, diff)
                };
                Some((rank, (duration, None)))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, d)| d)
    };
    pick(false).or_else(|| pick(true))
}

fn picture_url(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw).ok()?;
    let host = url.host_str()?;
    let is_netease = host.ends_with(".music.126.net");
    let is_qq = host == "y.gtimg.cn" && url.path().starts_with("/music/photo_new/");
    if !matches!(url.scheme(), "http" | "https")
        || (!is_netease && !is_qq)
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_scheme("https").ok()?;
    if is_netease {
        url.set_query(Some("param=256y256"));
    }
    Some(url)
}

fn qq_cover_url(album_mid: &str) -> Option<Url> {
    let mid = album_mid.trim();
    if mid.is_empty() || !mid.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    picture_url(&format!(
        "https://y.gtimg.cn/music/photo_new/T002R300x300M000{mid}.jpg"
    ))
}

fn select_qq_song(result: &Value, key: &TrackKey) -> Option<(f64, Option<Url>)> {
    let list = result.pointer("/req/data/body/song/list")?.as_array()?;
    let pick = |relaxed: bool| {
        list.iter()
            .filter_map(|song| {
                let artist = song["singer"]
                    .as_array()?
                    .iter()
                    .filter_map(|a| a["name"].as_str())
                    .collect::<Vec<_>>()
                    .join("、");
                let duration = seconds(&song["interval"], false);
                if !(1.0..=86400.0).contains(&duration) {
                    return None;
                }
                let name = song["name"].as_str()?;
                let (tier, diff) = if relaxed {
                    match_rank_relaxed(
                        &key.title,
                        &key.artist,
                        key.duration as f64,
                        name,
                        &artist,
                        duration,
                    )?
                } else {
                    let (version, diff) = match_rank(
                        &key.title,
                        &key.artist,
                        key.duration as f64,
                        name,
                        &artist,
                        duration,
                    )?;
                    if version {
                        return None;
                    }
                    (0, diff)
                };
                let album = &song["album"];
                let other_album = !key.album.is_empty()
                    && normalized(album["name"].as_str().unwrap_or_default())
                        != normalized(&key.album);
                let picture = album["mid"].as_str().and_then(qq_cover_url);
                Some(((tier, other_album, diff), (duration, picture)))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, details)| details)
    };
    pick(false).or_else(|| pick(true))
}

fn select_song(result: &Value, key: &TrackKey) -> Option<(f64, Option<Url>)> {
    let list = result.pointer("/result/songs")?.as_array()?;
    let pick = |relaxed: bool| {
        list.iter()
            .filter_map(|song| {
                let artist = song["ar"]
                    .as_array()?
                    .iter()
                    .filter_map(|a| a["name"].as_str())
                    .collect::<Vec<_>>()
                    .join("、");
                let duration = seconds(&song["dt"], true);
                if !(1.0..=86400.0).contains(&duration) {
                    return None;
                }
                let name = song["name"].as_str()?;
                let (tier, diff) = if relaxed {
                    match_rank_relaxed(
                        &key.title,
                        &key.artist,
                        key.duration as f64,
                        name,
                        &artist,
                        duration,
                    )?
                } else {
                    let (version, diff) = match_rank(
                        &key.title,
                        &key.artist,
                        key.duration as f64,
                        name,
                        &artist,
                        duration,
                    )?;
                    if version {
                        return None;
                    }
                    (0, diff)
                };
                let album = &song["al"];
                let other_album = !key.album.is_empty()
                    && normalized(album["name"].as_str().unwrap_or_default())
                        != normalized(&key.album);
                let picture = album["picUrl"].as_str().and_then(picture_url);
                // Without a reference duration keep catalog order, not the shortest recording.
                Some(((tier, other_album, diff), (duration, picture)))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, details)| details)
    };
    pick(false).or_else(|| pick(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn details_lru_reuses_artwork_and_evicts_the_oldest_entry() {
        let service = LyricsService::new(["netease"]);
        let key = |n: u32| TrackKey::new("player", &n.to_string(), "artist", "", 0.);
        let bytes: Arc<[u8]> = Arc::from([1, 2, 3]);
        for n in 0..16 {
            service.details.lock().unwrap().insert(
                key(n),
                TrackDetails {
                    duration_s: 200.,
                    cover: Some(bytes.clone()),
                    picture: None,
                },
            );
        }
        let hit = service.player_details(&key(0), true).await.unwrap();
        assert!(Arc::ptr_eq(&bytes, &hit.cover.unwrap()));
        let mut cache = service.details.lock().unwrap();
        cache.insert(key(16), TrackDetails::default());
        assert!(cache.get(&key(0)).is_some() && cache.get(&key(1)).is_none());
    }

    #[tokio::test]
    #[ignore = "requires live music catalog and artwork endpoints"]
    async fn catalog_returns_duration_cover_and_timed_lyrics() {
        let key = TrackKey::new("audio:cloudmusic", "孤勇者", "陈奕迅", "", 0.);
        let service = LyricsService::new(["netease"]);
        let details = service.player_details(&key, true).await.unwrap();
        assert!((250.0..260.0).contains(&details.duration_s));
        let bytes = details.cover.unwrap();
        assert!(bytes.starts_with(&[0xff, 0xd8]) || bytes.starts_with(b"\x89PNG"));
        assert!(
            service
                .fetch_key(key)
                .await
                .is_some_and(|lrc| lrc.lines.len() > 10)
        );
    }

    #[test]
    fn supplements_only_matching_tracks_and_trusted_artwork() {
        let data = serde_json::json!({"result":{"songs":[
            {"name":"夜", "ar":[{"name":"另一位"}], "dt":123000},
            {"name":"夜 (Live)", "ar":[{"name":"歌手"}], "dt":126000},
            {"name":"夜", "ar":[{"name":"歌手"}], "dt":200000,
             "al":{"picUrl":"http://p1.music.126.net/a.jpg"}},
            {"name":"夜", "ar":[{"name":"歌手"}], "dt":100000}
        ]}});
        let mut key = TrackKey::new("audio:cloudmusic", "夜", "歌手", "", 0.);
        let (duration, url) = select_song(&data, &key).unwrap();
        assert_eq!(duration, 200.);
        assert_eq!(
            url.unwrap().as_str(),
            "https://p1.music.126.net/a.jpg?param=256y256"
        );
        key.duration = 158;
        assert!(select_song(&data, &key).is_none());
        assert!(picture_url("https://p1.music.126.net.example.org/a.jpg").is_none());
        assert!(picture_url("http://localhost/a").is_none());
    }

    #[test]
    fn selects_qq_song_details_and_validates_cover_urls() {
        let data = serde_json::json!({
            "req": { "data": { "body": { "song": { "list": [
                {
                    "name": "孤勇者 (Live)",
                    "singer": [{"name": "陈奕迅"}],
                    "interval": 265,
                    "album": {"name": "Live", "mid": "001LIVE"}
                },
                {
                    "name": "孤勇者",
                    "singer": [{"name": "陈奕迅"}],
                    "interval": 256,
                    "album": {"name": "孤勇者", "mid": "001uaPM93kxk1R"}
                }
            ]}}}}
        });
        let key = TrackKey::new("audio:qqmusic", "孤勇者（动画主题曲）", "陈奕迅", "", 0.0);
        let (duration, url) = select_qq_song(&data, &key).unwrap();
        assert_eq!(duration, 256.0);
        assert_eq!(
            url.unwrap().as_str(),
            "https://y.gtimg.cn/music/photo_new/T002R300x300M000001uaPM93kxk1R.jpg"
        );
        assert!(qq_cover_url("../evil").is_none());
        assert!(picture_url("https://y.gtimg.cn/other/path.jpg").is_none());
    }
}
