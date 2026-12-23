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
    /// Track duration reported by the matched catalog entry (seconds, 0 if unknown).
    pub duration_s: f64,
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

    fn with_duration(mut self, duration_s: f64) -> Self {
        if duration_s.is_finite() && (1.0..=86400.0).contains(&duration_s) {
            self.duration_s = duration_s;
        }
        self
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
        Self {
            lines,
            duration_s: 0.0,
        }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Lrclib,
    Netease,
    Kugou,
    Qq,
    Custom,
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Lrclib => "lrclib",
            Self::Netease => "netease",
            Self::Kugou => "kugou",
            Self::Qq => "qq",
            Self::Custom => "custom",
        }
    }
}

/// Fetches synchronized lyrics concurrently across configured sources,
/// preferring earlier sources in configuration order, and caches hits.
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
        let mut sources = Vec::new();
        for name in lyrics_sources {
            let source = match name.as_ref().trim().to_ascii_lowercase().as_str() {
                "lrclib" | "lrclib.net" => Some(Source::Lrclib),
                "netease" | "163" | "网易云" | "网易云音乐" => Some(Source::Netease),
                "kugou" | "酷狗" | "酷狗音乐" => Some(Source::Kugou),
                "qq" | "qqmusic" | "qq音乐" => Some(Source::Qq),
                "custom" if !custom_url.trim().is_empty() => Some(Source::Custom),
                _ => None,
            };
            if let Some(s) = source
                && !sources.contains(&s)
            {
                sources.push(s);
            }
        }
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
        if key.title.is_empty() {
            return None;
        }

        {
            let mut cache = self.cache.lock().unwrap();
            if let Some(track) = cache.get(&key) {
                return Some(track);
            }
        }
        if self.sources.is_empty() {
            return None;
        }

        let started = std::time::Instant::now();
        let duration = key.duration as f64;
        let mut set = tokio::task::JoinSet::new();
        for (priority, &source) in self.sources.iter().enumerate() {
            let client = self.client.clone();
            let custom_url = self.custom_url.clone();
            let title = key.title.clone();
            let artist = key.artist.clone();
            let album = key.album.clone();
            set.spawn(async move {
                let outcome = match fetch_from_source(
                    &client,
                    source,
                    &custom_url,
                    &title,
                    &artist,
                    &album,
                    duration,
                )
                .await
                {
                    Ok(track) if track.fits(duration) => Ok(track),
                    Ok(_) => Err("duration_mismatch".to_owned()),
                    Err(reason) => Err(reason),
                };
                (priority, source, outcome)
            });
        }

        // Wait concurrently. Once a lower-priority source succeeds, give higher-priority
        // sources a brief grace window (600ms) so fast preferred sources still win,
        // without letting a blocked/hanging source stall the user for 5 seconds.
        const PRIORITY_GRACE: Duration = Duration::from_millis(600);
        let mut completed = vec![false; self.sources.len()];
        let mut outcomes: Vec<Option<String>> = vec![None; self.sources.len()];
        let mut best: Option<(usize, Source, LyricsTrack)> = None;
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
            let Ok((idx, source, outcome)) = next else {
                continue;
            };
            completed[idx] = true;
            match outcome {
                Ok(track) => {
                    outcomes[idx] = Some(format!("ok({}L)", track.lines.len()));
                    if best.as_ref().is_none_or(|(best_idx, _, _)| idx < *best_idx) {
                        best = Some((idx, source, track));
                        if deadline.is_none() {
                            deadline = Some(tokio::time::Instant::now() + PRIORITY_GRACE);
                        }
                    }
                }
                Err(reason) => {
                    outcomes[idx] = Some(reason);
                }
            }
            if let Some((best_idx, _, _)) = &best
                && completed[..*best_idx].iter().all(|&done| done)
            {
                break;
            }
        }
        set.abort_all();

        let summary = self
            .sources
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let status = outcomes[i].as_deref().unwrap_or("aborted");
                format!("{}:{status}", s.label())
            })
            .collect::<Vec<_>>()
            .join(", ");
        let elapsed_ms = started.elapsed().as_millis();

        if let Some((_, source, track)) = best {
            tracing::info!(
                source = source.label(),
                title = %key.title,
                artist = %key.artist,
                lines = track.lines.len(),
                dur_s = format_args!("{:.1}", track.duration_s),
                elapsed_ms,
                sources = %summary,
                "media.lyrics hit"
            );
            let track = Arc::new(track);
            self.cache.lock().unwrap().insert(key, Arc::clone(&track));
            Some(track)
        } else {
            tracing::info!(
                title = %key.title,
                artist = %key.artist,
                req_dur_s = format_args!("{:.1}", duration),
                elapsed_ms,
                sources = %summary,
                "media.lyrics miss"
            );
            None
        }
    }
}

async fn fetch_from_source(
    client: &Client,
    source: Source,
    custom_url: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration: f64,
) -> Result<LyricsTrack, String> {
    match source {
        Source::Lrclib => fetch_lrclib(client, title, artist, duration).await,
        Source::Netease => fetch_netease(client, title, artist, duration).await,
        Source::Kugou => {
            let (t, a) = (title.to_owned(), artist.to_owned());
            let cached = tokio::task::spawn_blocking(move || local::find(&t, &a, duration))
                .await
                .ok()
                .flatten();
            if let Some(track) = cached {
                Ok(track)
            } else {
                fetch_kugou(client, title, artist, duration).await
            }
        }
        Source::Qq => fetch_qq(client, title, artist, duration).await,
        Source::Custom => fetch_custom(client, custom_url, title, artist, album, duration).await,
    }
}

async fn fetch_custom(
    client: &Client,
    custom_url: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration: f64,
) -> Result<LyricsTrack, String> {
    let duration = format!("{duration:.0}");
    let mut address = custom_url.to_owned();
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
    let address = reqwest::Url::parse(&address).map_err(|_| "invalid_url".to_owned())?;
    if !matches!(address.scheme(), "http" | "https")
        || !address.has_host()
        || !address.username().is_empty()
        || address.password().is_some()
    {
        return Err("invalid_url".to_owned());
    }
    let response = client
        .get(address)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(classify_reqwest_err)?;
    if !response.status().is_success() {
        return Err(format!("http_{}", response.status().as_u16()));
    }
    let text = response.text().await.map_err(classify_reqwest_err)?;
    if let Ok(object) = serde_json::from_str::<Value>(&text) {
        ["lyrics", "lrc", "syncedLyrics"]
            .into_iter()
            .find_map(|key| parse_track(&object[key]))
            .ok_or_else(|| "no_synced_lyrics".to_owned())
    } else {
        let lrc = LyricsTrack::parse_lrc(&text);
        if lrc.lines.is_empty() {
            Err("no_synced_lyrics".to_owned())
        } else {
            Ok(lrc)
        }
    }
}

async fn fetch_lrclib(
    client: &Client,
    title: &str,
    artist: &str,
    duration: f64,
) -> Result<LyricsTrack, String> {
    const API: &str = "https://lrclib.net/api";
    let params = [("track_name", title), ("artist_name", artist)];
    let items = json_diag(client.get(format!("{API}/search")).query(&params)).await?;
    let list = items
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "empty_candidates".to_owned())?;
    let ranked = rank_items(list, title, artist, duration, |item| {
        Some((
            item["trackName"].as_str()?,
            item["artistName"].as_str()?.to_owned(),
            seconds(&item["duration"], false),
        ))
    });
    if ranked.is_empty() {
        return Err(format!("filtered(total={})", list.len()));
    }
    ranked
        .into_iter()
        .find_map(|(item, cand_dur)| {
            let track = parse_track(&item["syncedLyrics"])?.with_duration(cand_dur);
            track.fits(duration).then_some(track)
        })
        .ok_or_else(|| "no_synced_lyrics".to_owned())
}

async fn fetch_netease(
    client: &Client,
    title: &str,
    artist: &str,
    duration: f64,
) -> Result<LyricsTrack, String> {
    const API: &str = "https://music.163.com/api";
    let get = |path| {
        client
            .get(format!("{API}/{path}"))
            .header(reqwest::header::REFERER, "https://music.163.com/")
    };
    let keyword = format!("{title} {artist}");
    let result = json_diag(get("search/get/web").query(&[
        ("s", keyword.trim()),
        ("type", "1"),
        ("limit", "8"),
    ]))
    .await?;
    let list = result
        .pointer("/result/songs")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "empty_candidates".to_owned())?;
    let candidates = rank_items(list, title, artist, duration, |song| {
        let names = song["artists"]
            .as_array()
            .or_else(|| song["ar"].as_array())?
            .iter()
            .filter_map(|a| a["name"].as_str())
            .collect::<Vec<_>>()
            .join("、");
        let ms = song.get("duration").unwrap_or(&song["dt"]);
        Some((song["name"].as_str()?, names, seconds(ms, true)))
    });
    if candidates.is_empty() {
        return Err(format!("filtered(total={})", list.len()));
    }
    let mut last_err = "no_synced_lyrics".to_owned();
    for (song, cand_dur) in candidates.into_iter().take(2) {
        let Some(id) = song["id"].as_u64() else {
            continue;
        };
        match json_diag(get("song/lyric").query(&[("id", id.to_string().as_str()), ("lv", "1")]))
            .await
        {
            Ok(item) => {
                if let Some(track) = parse_track(&item["lrc"]["lyric"]) {
                    return Ok(track.with_duration(cand_dur));
                }
            }
            Err(err) => last_err = format!("lyric_{err}"),
        }
    }
    Err(last_err)
}

pub(super) async fn search_kugou(client: &Client, title: &str, artist: &str) -> Option<Value> {
    search_kugou_diag(client, title, artist).await.ok()
}

async fn search_kugou_diag(
    client: &Client,
    title: &str,
    artist: &str,
) -> Result<Value, String> {
    const API: &str = "https://lyrics.kugou.com";
    let keyword = if artist.is_empty() {
        title.to_owned()
    } else {
        format!("{artist} - {title}")
    };
    json_diag(client.get(format!("{API}/search")).query(&[
        ("ver", "1"),
        ("man", "yes"),
        ("client", "pc"),
        ("keyword", keyword.as_str()),
    ]))
    .await
}

async fn fetch_kugou(
    client: &Client,
    title: &str,
    artist: &str,
    duration: f64,
) -> Result<LyricsTrack, String> {
    const API: &str = "https://lyrics.kugou.com";
    let results = search_kugou_diag(client, title, artist).await?;
    let list = results["candidates"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "empty_candidates".to_owned())?;
    let candidates = rank_items(list, title, artist, duration, |item| {
        Some((
            item["song"].as_str()?,
            item["singer"].as_str()?.to_owned(),
            seconds(&item["duration"], true),
        ))
    });
    if candidates.is_empty() {
        return Err(format!("filtered(total={})", list.len()));
    }
    let mut last_err = "no_synced_lyrics".to_owned();
    for (item, cand_dur) in candidates.into_iter().take(2) {
        let (Some(id), Some(key)) = (item["id"].as_str(), item["accesskey"].as_str()) else {
            continue;
        };
        match json_diag(client.get(format!("{API}/download")).query(&[
            ("ver", "1"),
            ("client", "pc"),
            ("id", id),
            ("accesskey", key),
            ("fmt", "lrc"),
            ("charset", "utf8"),
        ]))
        .await
        {
            Ok(result) => {
                if let Some(text) = result["content"].as_str().and_then(decode_kugou_lrc) {
                    let track = LyricsTrack::parse_lrc(&text).with_duration(cand_dur);
                    if !track.lines.is_empty() {
                        return Ok(track);
                    }
                }
            }
            Err(err) => last_err = format!("download_{err}"),
        }
    }
    Err(last_err)
}

pub(super) async fn search_qq(client: &Client, title: &str, artist: &str) -> Option<Value> {
    search_qq_diag(client, title, artist).await.ok()
}

async fn search_qq_diag(client: &Client, title: &str, artist: &str) -> Result<Value, String> {
    let keyword = if artist.is_empty() {
        title.to_owned()
    } else {
        format!("{title} {artist}")
    };
    let payload = serde_json::json!({
        "comm": { "ct": 19, "cv": 1859, "uin": "0" },
        "req": {
            "method": "DoSearchForQQMusicDesktop",
            "module": "music.search.SearchCgiService",
            "param": {
                "grp": 1,
                "num_per_page": 8,
                "page_num": 1,
                "query": keyword.trim(),
                "search_type": 0
            }
        }
    });
    json_diag(
        client
            .post("https://u.y.qq.com/cgi-bin/musicu.fcg")
            .header(reqwest::header::REFERER, "https://y.qq.com/")
            .json(&payload),
    )
    .await
}

async fn fetch_qq(
    client: &Client,
    title: &str,
    artist: &str,
    duration: f64,
) -> Result<LyricsTrack, String> {
    let results = search_qq_diag(client, title, artist).await?;
    let list = results
        .pointer("/req/data/body/song/list")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "empty_candidates".to_owned())?;
    let candidates = rank_items(list, title, artist, duration, |song| {
        let singers = song["singer"]
            .as_array()?
            .iter()
            .filter_map(|s| s["name"].as_str())
            .collect::<Vec<_>>()
            .join("、");
        Some((
            song["name"].as_str()?,
            singers,
            seconds(&song["interval"], false),
        ))
    });
    if candidates.is_empty() {
        return Err(format!("filtered(total={})", list.len()));
    }
    let mut last_err = "no_synced_lyrics".to_owned();
    for (song, cand_dur) in candidates.into_iter().take(2) {
        let Some(mid) = song["mid"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        match json_diag(
            client
                .get("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg")
                .header(reqwest::header::REFERER, "https://y.qq.com/")
                .query(&[("songmid", mid), ("format", "json"), ("nobase64", "1")]),
        )
        .await
        {
            Ok(item) => {
                if let Some(track) = parse_track(&item["lyric"]) {
                    return Ok(track.with_duration(cand_dur));
                }
            }
            Err(err) => last_err = format!("lyric_{err}"),
        }
    }
    Err(last_err)
}

fn classify_reqwest_err(err: reqwest::Error) -> String {
    if err.is_timeout() {
        "timeout".into()
    } else if err.is_connect() {
        "connect_err".into()
    } else if let Some(status) = err.status() {
        format!("http_{}", status.as_u16())
    } else {
        "net_err".into()
    }
}

async fn json_diag(request: RequestBuilder) -> Result<Value, String> {
    let response = request
        .header(
            reqwest::header::USER_AGENT,
            concat!("wisland/", env!("CARGO_PKG_VERSION")),
        )
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(classify_reqwest_err)?;
    if !response.status().is_success() {
        return Err(format!("http_{}", response.status().as_u16()));
    }
    response
        .json()
        .await
        .map_err(|_| "invalid_json".to_owned())
}

async fn json(request: RequestBuilder) -> Option<Value> {
    json_diag(request).await.ok()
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

fn strip_title_suffix(value: &str) -> String {
    let head = value
        .split(['(', '（', '[', '【', '《'])
        .next()
        .unwrap_or(value);
    let head = head.split(" - ").next().unwrap_or(head);
    normalized(head)
}

fn artist_parts(value: &str) -> Vec<String> {
    static SEP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\s*(?:[,&/、;，×]|\b(?:feat\.?|ft\.?|featuring)\b)\s*").unwrap()
    });
    let mut out = Vec::new();
    for piece in SEP.split(value) {
        let full = normalized(piece);
        if !full.is_empty() {
            out.push(full);
        }
        // Also extract base name before parenthetical aliases, e.g. "周杰伦 (Jay Chou)".
        if let Some((head, tail)) = piece.split_once(['(', '（']) {
            let head_norm = normalized(head);
            if !head_norm.is_empty() && !out.contains(&head_norm) {
                out.push(head_norm);
            }
            let alias = normalized(tail.trim_end_matches([')', '）']));
            if !alias.is_empty() && !out.contains(&alias) {
                out.push(alias);
            }
        }
    }
    out
}

fn artist_matches_relaxed(query: &str, candidate: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let q_full = normalized(query);
    let c_full = normalized(candidate);
    if q_full == c_full {
        return true;
    }
    let q_parts = artist_parts(query);
    let c_parts = artist_parts(candidate);
    q_parts.iter().any(|q| {
        c_parts.iter().any(|c| {
            q == c || (q.chars().count() >= 2 && c.chars().count() >= 2 && (c.contains(q.as_str()) || q.contains(c.as_str())))
        })
    })
}

fn has_unwanted_variant(query: &str, candidate: &str) -> bool {
    let q = query.to_ascii_lowercase();
    let c = candidate.to_ascii_lowercase();
    const TAGS: [&str; 10] = [
        "live",
        "dj",
        "remix",
        "cover",
        "instrumental",
        "伴奏",
        "翻唱",
        "纯音乐",
        "钢琴",
        "变速",
    ];
    TAGS.iter().any(|tag| c.contains(tag) && !q.contains(tag))
}

/// Stage-2 fallback matcher when strict `match_rank` returns no candidates.
/// Handles missing duration (`duration <= 0`), parenthetical version tags, and
/// multi-format artist names while still rejecting wrong artists and short clips.
pub(super) fn match_rank_relaxed(
    title: &str,
    artist: &str,
    duration: f64,
    name: &str,
    singer: &str,
    seconds: f64,
) -> Option<(u8, u32)> {
    if !artist_matches_relaxed(artist, singer) {
        return None;
    }
    let exact_title = normalized(title) == normalized(name);
    let base_title = strip_title_suffix(title);
    let base_name = strip_title_suffix(name);
    if !exact_title && (base_title.is_empty() || base_title != base_name) {
        return None;
    }
    let diff = if duration > 0. {
        if seconds <= 0. || (seconds - duration).abs() > 12. {
            return None;
        }
        (seconds - duration).abs()
    } else {
        if seconds > 0. && seconds < 30. {
            return None;
        }
        0.
    };
    let variant_penalty = u8::from(has_unwanted_variant(title, name));
    let tier = if exact_title { 0 } else { 1 } + variant_penalty * 2;
    Some((tier, (diff * 1000.) as u32))
}

/// Two-stage candidate ranking: strict matches first; if none match, fall back
/// to relaxed base-title / artist matching so songs with version suffixes or
/// unknown duration still resolve.
fn rank_items<'a, F>(
    items: &'a [Value],
    title: &str,
    artist: &str,
    duration: f64,
    extract: F,
) -> Vec<(&'a Value, f64)>
where
    F: Fn(&'a Value) -> Option<(&'a str, String, f64)>,
{
    let mut strict = Vec::new();
    for item in items {
        let Some((name, singer, sec)) = extract(item) else {
            continue;
        };
        if let Some(rank) = match_rank(title, artist, duration, name, &singer, sec) {
            strict.push((rank, item, sec));
        }
    }
    if !strict.is_empty() {
        strict.sort_by_key(|(rank, _, _)| *rank);
        return strict.into_iter().map(|(_, item, sec)| (item, sec)).collect();
    }
    let mut relaxed = Vec::new();
    for item in items {
        let Some((name, singer, sec)) = extract(item) else {
            continue;
        };
        if let Some(rank) = match_rank_relaxed(title, artist, duration, name, &singer, sec) {
            relaxed.push((rank, item, sec));
        }
    }
    relaxed.sort_by_key(|(rank, _, _)| *rank);
    relaxed.into_iter().map(|(_, item, sec)| (item, sec)).collect()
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

    #[test]
    fn relaxed_fallback_rescues_suffixed_titles_and_multi_format_artists() {
        let items = vec![
            serde_json::json!({"name": "孤勇者 (Live)", "singer": "陈奕迅", "dur": 260.0}),
            serde_json::json!({"name": "孤勇者", "singer": "陈奕迅 (Eason Chan)", "dur": 256.0}),
            serde_json::json!({"name": "孤勇者", "singer": "翻唱者", "dur": 256.0}),
            serde_json::json!({"name": "孤勇者", "singer": "陈奕迅", "dur": 15.0}),
        ];
        // Unknown duration + suffixed player title should fall back cleanly to the studio track.
        let ranked = rank_items(
            &items,
            "孤勇者（《双城之战》主题曲）",
            "陈奕迅",
            0.0,
            |v| {
                Some((
                    v["name"].as_str()?,
                    v["singer"].as_str()?.to_owned(),
                    v["dur"].as_f64()?,
                ))
            },
        );
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].0["name"], "孤勇者");
        assert_eq!(ranked[0].1, 256.0);
        assert_eq!(ranked[1].0["name"], "孤勇者 (Live)");

        // Artist with feat. matches lead singer in relaxed mode, wrong singer stays rejected.
        assert!(match_rank_relaxed(
            "Fortnight (feat. Post Malone)",
            "Taylor Swift feat. Post Malone",
            0.0,
            "Fortnight",
            "Taylor Swift",
            228.0
        )
        .is_some());
        assert!(match_rank_relaxed("孤勇者", "陈奕迅", 0.0, "孤勇者", "别人", 256.0).is_none());
    }

    #[test]
    fn parses_qq_source_aliases_and_deduplicates() {
        let service = LyricsService::new(["kugou", "QQ音乐", "qq", "netease", "lrclib"]);
        assert_eq!(
            service.sources,
            vec![Source::Kugou, Source::Qq, Source::Netease, Source::Lrclib]
        );
    }
}
