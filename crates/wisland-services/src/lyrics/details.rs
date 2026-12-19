use super::{LyricsService, Source, TrackKey, json, match_rank, normalized, seconds};
use reqwest::Url;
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
    /// Use the configured music catalog only when the player lacks these fields.
    /// This endpoint includes album artwork even for songs without timed lyrics.
    pub async fn player_details(&self, key: &TrackKey, need_cover: bool) -> Option<TrackDetails> {
        if key.title.is_empty()
            || key.artist.is_empty()
            || !self.sources.iter().any(|s| matches!(s, Source::Netease))
        {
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
        let keyword = format!("{} {}", key.title, key.artist);
        let result = json(
            self.client
                .get("https://music.163.com/api/cloudsearch/pc")
                .header(reqwest::header::REFERER, "https://music.163.com/")
                .query(&[("s", keyword.as_str()), ("type", "1"), ("limit", "8")]),
        )
        .await?;
        select_song(&result, key)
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

fn picture_url(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.host_str()?.ends_with(".music.126.net")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_scheme("https").ok()?;
    url.set_query(Some("param=256y256"));
    Some(url)
}

fn select_song(result: &Value, key: &TrackKey) -> Option<(f64, Option<Url>)> {
    result
        .pointer("/result/songs")?
        .as_array()?
        .iter()
        .filter_map(|song| {
            let artist = song["ar"]
                .as_array()?
                .iter()
                .filter_map(|a| a["name"].as_str())
                .collect::<Vec<_>>()
                .join("、");
            let duration = seconds(&song["dt"], true);
            let (version, diff) = match_rank(
                &key.title,
                &key.artist,
                key.duration as f64,
                song["name"].as_str()?,
                &artist,
                duration,
            )?;
            if version || !(1.0..=86400.0).contains(&duration) {
                return None;
            }
            let album = &song["al"];
            let other_album = !key.album.is_empty()
                && normalized(album["name"].as_str().unwrap_or_default()) != normalized(&key.album);
            let picture = album["picUrl"].as_str().and_then(picture_url);
            // Without a reference duration keep catalog order, not the shortest recording.
            let rank = (other_album, diff);
            Some((rank, (duration, picture)))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, details)| details)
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
}
