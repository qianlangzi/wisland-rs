mod details;
mod local;
pub use details::TrackDetails;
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
        let offset = raw
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("[offset:")?
                    .strip_suffix(']')?
                    .trim()
                    .parse::<i32>()
                    .ok()
            })
            .unwrap_or_default() as f64
            / 1000.;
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
                time_s: (time_s - offset).max(0.),
                text: rest.to_owned(),
            }));
        }
        Self::prepare(lines)
    }

    fn fits(&self, duration: f64) -> bool {
        self.lines
            .last()
            .is_some_and(|l| duration <= 0. || l.time_s <= duration + 3.)
    }

    fn prepare(mut lines: Vec<LyricLine>) -> Self {
        static CREDIT: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"^[^\s:：]{1,12}[:：]").unwrap());
        for l in &mut lines {
            l.text = l
                .text
                .replace('\u{feff}', "")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#39;", "'")
                .replace("&apos;", "'")
                .replace("&amp;", "&")
                .trim()
                .to_owned();
        }
        lines.sort_by(|left, right| left.time_s.total_cmp(&right.time_s));
        let skip = lines
            .iter()
            .take_while(|l| l.text.is_empty() || (l.time_s < 40. && CREDIT.is_match(&l.text)))
            .count();
        lines.drain(..skip);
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

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct TrackKey {
    pub player: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u32,
}
impl TrackKey {
    pub fn new(player: &str, title: &str, artist: &str, album: &str, duration: f64) -> Self {
        Self {
            player: player.to_lowercase(),
            title: title.trim().into(),
            artist: artist.trim().into(),
            album: album.trim().into(),
            duration: duration.round() as u32,
        }
    }
}
const CACHE_CAPACITY: usize = 128;

#[derive(Default)]
struct TrackCache<T, const CAP: usize> {
    tracks: HashMap<TrackKey, T>,
    recency: VecDeque<TrackKey>,
}

impl<T: Clone, const CAP: usize> TrackCache<T, CAP> {
    fn get(&mut self, key: &TrackKey) -> Option<T> {
        let value = self.tracks.get(key)?.clone();
        self.touch(key);
        Some(value)
    }

    fn touch(&mut self, key: &TrackKey) {
        self.recency.retain(|entry| entry != key);
        self.recency.push_back(key.clone());
    }

    fn insert(&mut self, key: TrackKey, track: T) {
        self.touch(&key);
        self.tracks.insert(key, track);
        if self.tracks.len() > CAP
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
    cache: Mutex<TrackCache<Arc<LyricsTrack>, CACHE_CAPACITY>>,
    details: Mutex<TrackCache<TrackDetails, 16>>,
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
            client: crate::shared_http_client(),
            sources,
            custom_url: custom_url.trim().into(),
            cache: Mutex::default(),
            details: Mutex::default(),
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
        self.fetch_key(TrackKey::new("", title, artist, album, duration))
            .await
    }

    pub async fn fetch_key(&self, key: TrackKey) -> Option<Arc<LyricsTrack>> {
        let (title, artist, album, duration) = (
            key.title.as_str(),
            key.artist.as_str(),
            key.album.as_str(),
            key.duration as f64,
        );
        if title.is_empty() {
            return None;
        }

        {
            let mut cache = self.cache.lock().unwrap();
            if let Some(track) = cache.get(&key) {
                return Some(track);
            }
        }
        for source in &self.sources {
            let track = match source {
                Source::Lrclib => self.lrclib(title, artist, duration).await,
                Source::Netease => self.netease(title, artist, duration).await,
                Source::Kugou => {
                    let (t, a) = (title.to_owned(), artist.to_owned());
                    let cached = tokio::task::spawn_blocking(move || local::find(&t, &a, duration))
                        .await
                        .ok()
                        .flatten();
                    if cached.is_some() {
                        cached
                    } else {
                        self.kugou(title, artist, duration).await
                    }
                }
                Source::Custom => self.custom(title, artist, album, duration).await,
            };
            if let Some(track) = track.filter(|track| track.fits(duration)) {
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

    async fn lrclib(&self, title: &str, artist: &str, duration: f64) -> Option<LyricsTrack> {
        const API: &str = "https://lrclib.net/api";
        let params = [("track_name", title), ("artist_name", artist)];
        let items = json(self.client.get(format!("{API}/search")).query(&params)).await?;
        items
            .as_array()?
            .iter()
            .filter_map(|item| {
                let rank = match_rank(
                    title,
                    artist,
                    duration,
                    item["trackName"].as_str()?,
                    item["artistName"].as_str()?,
                    seconds(&item["duration"], false),
                )?;
                Some((rank, parse_track(&item["syncedLyrics"])?))
            })
            .filter(|(_, track)| track.fits(duration))
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, track)| track)
    }

    async fn netease(&self, title: &str, artist: &str, duration: f64) -> Option<LyricsTrack> {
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
        let mut candidates: Vec<_> = result
            .pointer("/result/songs")?
            .as_array()?
            .iter()
            .filter_map(|song| {
                let names = song["artists"]
                    .as_array()
                    .or_else(|| song["ar"].as_array())?
                    .iter()
                    .filter_map(|a| a["name"].as_str())
                    .collect::<Vec<_>>()
                    .join("、");
                let ms = song.get("duration").unwrap_or(&song["dt"]);
                Some((
                    match_rank(
                        title,
                        artist,
                        duration,
                        song["name"].as_str()?,
                        &names,
                        seconds(ms, true),
                    )?,
                    song,
                ))
            })
            .collect();
        candidates.sort_by_key(|(rank, _)| *rank);
        for (_, song) in candidates.into_iter().take(2) {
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

    async fn kugou(&self, title: &str, artist: &str, duration: f64) -> Option<LyricsTrack> {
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
        let mut candidates: Vec<_> = results["candidates"]
            .as_array()?
            .iter()
            .filter_map(|item| {
                Some((
                    match_rank(
                        title,
                        artist,
                        duration,
                        item["song"].as_str()?,
                        item["singer"].as_str()?,
                        seconds(&item["duration"], true),
                    )?,
                    item,
                ))
            })
            .collect();
        candidates.sort_by_key(|(rank, _)| *rank);
        for (_, item) in candidates.into_iter().take(2) {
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

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn seconds(v: &Value, milliseconds: bool) -> f64 {
    let n = v
        .as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .unwrap_or_default();
    if milliseconds { n / 1000. } else { n }
}
fn match_rank(
    title: &str,
    artist: &str,
    duration: f64,
    name: &str,
    singer: &str,
    seconds: f64,
) -> Option<(bool, u32)> {
    let parts = |s: &str| {
        s.split([',', '&', '/', '、', ';', '，'])
            .map(normalized)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
    };
    if !artist.is_empty() && normalized(artist) != normalized(singer) {
        let names = parts(singer);
        if !parts(artist).iter().any(|a| names.contains(a)) {
            return None;
        }
    }
    let version = normalized(title) != normalized(name);
    // With no reference duration every exact match must retain catalog order.
    let diff = if duration > 0. {
        (seconds - duration).abs()
    } else {
        0.
    };
    if duration > 0. && (seconds <= 0. || diff > 8.) {
        return None;
    }
    if version {
        let base = |s: &str| normalized(s.split(['(', '（', '[', '【']).next().unwrap_or_default());
        if duration <= 0. || diff > 2. || base(title).is_empty() || base(title) != base(name) {
            return None;
        }
    }
    Some((version, (diff * 1000.) as u32))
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
    fn unknown_duration_preserves_catalog_order_over_short_versions() {
        for duration in [0., -1.] {
            let mut candidates = [240., 30., 90.];
            candidates
                .sort_by_key(|s| match_rank("曲", "歌手", duration, "曲", "歌手", *s).unwrap());
            assert_eq!(candidates, [240., 30., 90.]);
            assert!(match_rank("曲", "歌手", duration, "曲 (Live)", "歌手", 30.).is_none());
        }
    }

    #[test]
    fn rejects_wrong_singer_or_duration_and_prefers_exact_version() {
        let rank =
            |name, artist, length| match_rank("测试 (Live)", "歌手", 180., name, artist, length);
        assert!(rank("测试 (Live)", "别人", 180.).is_none());
        assert!(rank("测试 (Live)", "歌手", 200.).is_none());
        assert!(rank("测试（Live）", "歌手", 181.).unwrap() < rank("测试", "歌手", 180.).unwrap());
        assert!(match_rank("测试", "歌手", 0., "测试（Live）", "歌手", 180.).is_none());
        assert_ne!(
            TrackKey::new("kugou", "T", "A", "live", 180.),
            TrackKey::new("kugou", "T", "A", "studio", 180.)
        );
        assert_ne!(
            TrackKey::new("kugou", "T", "A", "", 180.),
            TrackKey::new("kugou", "T", "A", "", 188.)
        );
        assert_ne!(
            TrackKey::new("kugou", "T", "A", "", 180.),
            TrackKey::new("other", "T", "A", "", 180.)
        );
    }

    #[test]
    fn trims_opening_credits_and_applies_lrc_offset() {
        let track = LyricsTrack::parse_lrc(
            "[offset:150]\n[00:01]作词：作者\n[00:02]我\u{feff}们 &amp; 你们",
        );
        assert_eq!(track.line_at(1.849), None);
        assert_eq!(track.line_at(1.85), Some((0, "我们 & 你们")));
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
        let key = TrackKey::new("", "Song", "Artist", "", 0.);
        let track = Arc::new(LyricsTrack::parse_lrc("[00:01.00]line"));
        {
            let mut cache = service.cache.lock().unwrap();
            cache.insert(key.clone(), Arc::clone(&track));
            for index in 1..CACHE_CAPACITY {
                cache.insert(
                    TrackKey::new("", &index.to_string(), "", "", 0.),
                    Arc::clone(&track),
                );
            }
        }
        assert!(Arc::ptr_eq(
            &service.fetch(" Song ", "Artist").await.unwrap(),
            &track
        ));
        assert!(service.fetch("Song", "Other").await.is_none());
        let mut cache = service.cache.lock().unwrap();
        cache.insert(TrackKey::new("", "new", "", "", 0.), track);
        assert!(cache.tracks.contains_key(&key));
        assert!(
            !cache
                .tracks
                .contains_key(&TrackKey::new("", "1", "", "", 0.))
        );
    }
}
