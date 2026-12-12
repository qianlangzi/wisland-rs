use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::{Client, RequestBuilder};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct LyricLine {
    pub time_s: f64,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LyricsTrack {
    pub lines: Vec<LyricLine>,
}

impl LyricsTrack {
    pub fn parse_lrc(raw: &str) -> Self {
        let mut lines = Vec::new();
        for raw_line in raw.lines() {
            let mut rest = raw_line.trim().trim_start_matches('\u{feff}');
            let mut times = Vec::new();
            while let Some((tag, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
                let Some(time) = timestamp(tag) else { break };
                times.push(time);
                rest = tail.trim_start();
            }
            if rest.is_empty()
                || (rest.starts_with('[') && rest.ends_with(']') && rest.contains(':'))
            {
                continue;
            }
            lines.extend(times.into_iter().map(|time_s| LyricLine {
                time_s,
                text: rest.to_owned(),
            }));
        }
        lines.sort_by(|left, right| left.time_s.total_cmp(&right.time_s));
        Self { lines }
    }

    /// Returns the last line at or before the position, including the final line.
    pub fn line_at(&self, pos_s: f64) -> Option<(usize, &str)> {
        let index = self
            .lines
            .partition_point(|line| line.time_s <= pos_s)
            .checked_sub(1)?;
        Some((index, &self.lines[index].text))
    }
}

fn timestamp(tag: &str) -> Option<f64> {
    let (minutes, rest) = tag.split_once(':')?;
    let (seconds, fraction) = rest.split_once(['.', ':']).unwrap_or((rest, ""));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(minutes)
        || !digits(seconds)
        || seconds.len() > 2
        || fraction.len() > 3
        || (!fraction.is_empty() && !digits(fraction))
        || (fraction.is_empty() && rest != seconds)
    {
        return None;
    }
    let minutes = minutes.parse::<u32>().ok()?;
    let seconds = seconds.parse::<u32>().ok()?;
    if seconds >= 60 {
        return None;
    }
    let millis = fraction.parse::<u32>().unwrap_or(0) * 10_u32.pow(3 - fraction.len() as u32);
    Some((f64::from(minutes) * 60_000.0 + f64::from(seconds * 1000 + millis)) / 1000.0)
}

type TrackKey = (String, String);
const CACHE_CAPACITY: usize = 128;

#[derive(Default)]
struct TrackCache {
    tracks: HashMap<TrackKey, Arc<LyricsTrack>>,
    recency: VecDeque<TrackKey>,
}

impl TrackCache {
    fn touch(&mut self, key: &TrackKey) {
        self.recency.retain(|entry| entry != key);
        self.recency.push_back(key.clone());
    }

    fn insert(&mut self, key: TrackKey, track: Arc<LyricsTrack>) {
        self.touch(&key);
        self.tracks.insert(key, track);
        if self.tracks.len() > CACHE_CAPACITY
            && let Some(oldest) = self.recency.pop_front()
        {
            self.tracks.remove(&oldest);
        }
    }
}

#[derive(Clone, Copy)]
enum Source {
    Lrclib,
    Netease,
    Kugou,
    Custom,
}

/// Fetches synchronized lyrics in configuration order and caches successful tracks.
pub struct LyricsService {
    client: Client,
    sources: Vec<Source>,
    custom_url: String,
    cache: Mutex<TrackCache>,
}

impl LyricsService {
    pub fn new(lyrics_sources: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        Self::configured(lyrics_sources, "")
    }

    pub fn configured(
        lyrics_sources: impl IntoIterator<Item = impl AsRef<str>>,
        custom_url: &str,
    ) -> Self {
        let sources = lyrics_sources
            .into_iter()
            .filter_map(
                |name| match name.as_ref().trim().to_ascii_lowercase().as_str() {
                    "lrclib" | "lrclib.net" => Some(Source::Lrclib),
                    "netease" | "163" | "网易云" | "网易云音乐" => Some(Source::Netease),
                    "kugou" | "酷狗" | "酷狗音乐" => Some(Source::Kugou),
                    "custom" if !custom_url.trim().is_empty() => Some(Source::Custom),
                    _ => None,
                },
            )
            .collect();
        Self {
            client: Client::new(),
            sources,
            custom_url: custom_url.trim().into(),
            cache: Mutex::default(),
        }
    }

    pub async fn fetch(&self, title: &str, artist: &str) -> Option<Arc<LyricsTrack>> {
        self.fetch_track(title, artist, "", 0.0).await
    }

    pub async fn fetch_track(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration: f64,
    ) -> Option<Arc<LyricsTrack>> {
        let (title, artist) = (title.trim(), artist.trim());
        if title.is_empty() {
            return None;
        }
        let key = (title.to_owned(), artist.to_owned());
        {
            let mut cache = self.cache.lock().unwrap();
            if let Some(track) = cache.tracks.get(&key).cloned() {
                cache.touch(&key);
                return Some(track);
            }
        }
        for source in &self.sources {
            let track = match source {
                Source::Lrclib => self.lrclib(title, artist).await,
                Source::Netease => self.netease(title, artist).await,
                Source::Kugou => self.kugou(title, artist).await,
                Source::Custom => self.custom(title, artist, album, duration).await,
            };
            if let Some(track) = track {
                let track = Arc::new(track);
                self.cache.lock().unwrap().insert(key, Arc::clone(&track));
                return Some(track);
            }
        }
        None
    }

    async fn custom(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration: f64,
    ) -> Option<LyricsTrack> {
        let duration = format!("{duration:.0}");
        let mut address = self.custom_url.clone();
        for (key, value) in [
            ("{title}", title),
            ("{artist}", artist),
            ("{album}", album),
            ("{duration}", &duration),
            ("{song_id}", ""),
        ] {
            let encoded: String = reqwest::Url::parse("https://localhost/")
                .ok()
                .map(|mut url| {
                    url.query_pairs_mut().append_pair("v", value);
                    url.query()
                        .unwrap_or("v=")
                        .trim_start_matches("v=")
                        .replace('+', "%20")
                })
                .unwrap_or_default();
            address = address.replace(key, &encoded);
        }
        let address = reqwest::Url::parse(&address).ok()?;
        if !matches!(address.scheme(), "http" | "https")
            || !address.has_host()
            || !address.username().is_empty()
            || address.password().is_some()
        {
            return None;
        }
        let text = self
            .client
            .get(address)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .text()
            .await
            .ok()?;
        if let Ok(object) = serde_json::from_str::<Value>(&text) {
            ["lyrics", "lrc", "syncedLyrics"]
                .into_iter()
                .find_map(|key| parse_track(&object[key]))
        } else {
            let lrc = LyricsTrack::parse_lrc(&text);
            (!lrc.lines.is_empty()).then_some(lrc)
        }
    }

    async fn lrclib(&self, title: &str, artist: &str) -> Option<LyricsTrack> {
        const API: &str = "https://lrclib.net/api";
        let params = [("track_name", title), ("artist_name", artist)];
        if let Some(item) = json(self.client.get(format!("{API}/get")).query(&params)).await
            && let Some(track) = parse_track(&item["syncedLyrics"])
        {
            return Some(track);
        }
        let items = json(self.client.get(format!("{API}/search")).query(&params)).await?;
        items
            .as_array()?
            .iter()
            .filter(|item| {
                matches_name(&item["trackName"], title)
                    && (artist.is_empty() || matches_name(&item["artistName"], artist))
            })
            .find_map(|item| parse_track(&item["syncedLyrics"]))
    }

    async fn netease(&self, title: &str, artist: &str) -> Option<LyricsTrack> {
        const API: &str = "https://music.163.com/api";
        let get = |path| {
            self.client
                .get(format!("{API}/{path}"))
                .header(reqwest::header::REFERER, "https://music.163.com/")
        };
        let keyword = format!("{title} {artist}");
        let result = json(get("search/get/web").query(&[
            ("s", keyword.trim()),
            ("type", "1"),
            ("limit", "8"),
        ]))
        .await?;
        for song in result.pointer("/result/songs")?.as_array()? {
            let artists = song["artists"].as_array().or_else(|| song["ar"].as_array());
            if !matches_name(&song["name"], title)
                || (!artist.is_empty()
                    && !artists.is_some_and(|names| {
                        names.iter().any(|name| matches_name(&name["name"], artist))
                    }))
            {
                continue;
            }
            let Some(id) = song["id"].as_u64() else {
                continue;
            };
            if let Some(item) =
                json(get("song/lyric").query(&[("id", id.to_string().as_str()), ("lv", "1")])).await
                && let Some(track) = parse_track(&item["lrc"]["lyric"])
            {
                return Some(track);
            }
        }
        None
    }

    async fn kugou(&self, title: &str, artist: &str) -> Option<LyricsTrack> {
        const API: &str = "https://lyrics.kugou.com";
        let keyword = if artist.is_empty() {
            title.to_owned()
        } else {
            format!("{artist} - {title}")
        };
        let results = json(self.client.get(format!("{API}/search")).query(&[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("keyword", keyword.as_str()),
        ]))
        .await?;
        for item in results["candidates"].as_array()? {
            if !matches_name(&item["song"], title)
                || (!artist.is_empty() && !matches_name(&item["singer"], artist))
            {
                continue;
            }
            let (Some(id), Some(key)) = (item["id"].as_str(), item["accesskey"].as_str()) else {
                continue;
            };
            let Some(result) = json(self.client.get(format!("{API}/download")).query(&[
                ("ver", "1"),
                ("client", "pc"),
                ("id", id),
                ("accesskey", key),
                ("fmt", "lrc"),
                ("charset", "utf8"),
            ]))
            .await
            else {
                continue;
            };
            if let Some(text) = result["content"].as_str().and_then(decode_kugou_lrc) {
                let track = LyricsTrack::parse_lrc(&text);
                if !track.lines.is_empty() {
                    return Some(track);
                }
            }
        }
        None
    }
}

async fn json(request: RequestBuilder) -> Option<Value> {
    request
        .header(
            reqwest::header::USER_AGENT,
            concat!("wisland/", env!("CARGO_PKG_VERSION")),
        )
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()
}

fn matches_name(value: &Value, expected: &str) -> bool {
    value
        .as_str()
        .is_some_and(|name| name.trim().to_lowercase() == expected.to_lowercase())
}

fn parse_track(value: &Value) -> Option<LyricsTrack> {
    let track = LyricsTrack::parse_lrc(value.as_str()?);
    (!track.lines.is_empty()).then_some(track)
}

fn decode_kugou_lrc(encoded: &str) -> Option<String> {
    let mut output = Vec::with_capacity(encoded.len() / 4 * 3);
    let mut bits = 0_u8;
    let mut buffer = 0_u16;
    for byte in encoded.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u16::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
        }
    }
    if bits >= 6 || buffer & ((1 << bits) - 1) != 0 {
        return None;
    }
    String::from_utf8(output).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiple_timestamps_and_chinese_to_millisecond_precision() {
        let track = LyricsTrack::parse_lrc(
            "\u{feff}[ar:歌手]\r\n[00:12.00][01:24.50]  月光 \r\n[00:01.005]你好\n[00:01.05]世界\n[00:03.00]\n[00:61.10]invalid\nuntimed",
        );
        let lines: Vec<_> = track
            .lines
            .iter()
            .map(|line| (line.time_s, line.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (1.005, "你好"),
                (1.05, "世界"),
                (12.0, "月光"),
                (84.5, "月光")
            ]
        );
    }

    #[test]
    fn finds_active_line_at_and_between_boundaries() {
        let track = LyricsTrack::parse_lrc("[00:01.005]一\n[00:02.00]二\n[00:02.00]三");
        assert_eq!(track.line_at(1.004), None);
        assert_eq!(track.line_at(1.005), Some((0, "一")));
        assert_eq!(track.line_at(1.999), Some((0, "一")));
        assert_eq!(track.line_at(2.0), Some((2, "三")));
        assert_eq!(track.line_at(10.0), Some((2, "三")));
        assert_eq!(track.line_at(f64::NAN), None);
        assert_eq!(LyricsTrack::default().line_at(0.0), None);
    }

    #[test]
    fn decodes_kugou_utf8_lyrics() {
        assert_eq!(
            decode_kugou_lrc("WzAwOjAxLjAwXeS9oOWlvQ==").as_deref(),
            Some("[00:01.00]你好")
        );
        assert_eq!(decode_kugou_lrc("a"), None);
    }

    #[tokio::test]
    async fn serves_cached_tracks_by_title_and_artist_and_refreshes_recency() {
        let service = LyricsService::new(["unknown"]);
        let key = (String::from("Song"), String::from("Artist"));
        let track = Arc::new(LyricsTrack::parse_lrc("[00:01.00]line"));
        {
            let mut cache = service.cache.lock().unwrap();
            cache.insert(key.clone(), Arc::clone(&track));
            for index in 1..CACHE_CAPACITY {
                cache.insert((index.to_string(), String::new()), Arc::clone(&track));
            }
        }
        assert!(Arc::ptr_eq(
            &service.fetch(" Song ", "Artist").await.unwrap(),
            &track
        ));
        assert!(service.fetch("Song", "Other").await.is_none());
        let mut cache = service.cache.lock().unwrap();
        cache.insert((String::from("new"), String::new()), track);
        assert!(cache.tracks.contains_key(&key));
        assert!(
            !cache
                .tracks
                .contains_key(&(String::from("1"), String::new()))
        );
    }
}
