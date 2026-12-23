use std::sync::{Arc, Mutex};
use std::time::Instant;

use regex::Regex;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tracing::{info, warn};
use wisland_services::lyrics::{LyricLine, LyricsTrack};

use crate::workers::AsyncMsg;

pub const BRIDGE_PORT: u16 = 18771;
pub const BRIDGE_URL: &str = "http://127.0.0.1:18771/";
const MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubtitleMode {
    #[default]
    Zh,
    Original,
    Bilingual,
}

impl SubtitleMode {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.unwrap_or("zh").trim().to_ascii_lowercase().as_str() {
            "original" | "orig" => Self::Original,
            "bilingual" | "both" => Self::Bilingual,
            _ => Self::Zh,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BilibiliPayload {
    pub title: String,
    pub artist: String,
    pub duration_s: f64,
    pub lines: Vec<SubtitleCue>,
    pub zh_lines: Vec<SubtitleCue>,
    pub orig_lines: Vec<SubtitleCue>,
}

impl BilibiliPayload {
    pub fn has_any_subtitles(&self) -> bool {
        !self.zh_lines.is_empty() || !self.orig_lines.is_empty() || !self.lines.is_empty()
    }

    pub fn build_track(&self, mode: SubtitleMode) -> Option<LyricsTrack> {
        let cues = match mode {
            SubtitleMode::Zh => {
                if !self.zh_lines.is_empty() {
                    self.zh_lines.clone()
                } else if !self.orig_lines.is_empty() {
                    self.orig_lines.clone()
                } else {
                    self.lines.clone()
                }
            }
            SubtitleMode::Original => {
                if !self.orig_lines.is_empty() {
                    self.orig_lines.clone()
                } else if !self.zh_lines.is_empty() {
                    self.zh_lines.clone()
                } else {
                    self.lines.clone()
                }
            }
            SubtitleMode::Bilingual => {
                if !self.orig_lines.is_empty() && !self.zh_lines.is_empty() {
                    merge_bilingual(&self.orig_lines, &self.zh_lines)
                } else if !self.zh_lines.is_empty() {
                    self.zh_lines.clone()
                } else if !self.orig_lines.is_empty() {
                    self.orig_lines.clone()
                } else {
                    self.lines.clone()
                }
            }
        };
        subtitles_to_track(cues)
    }
}

#[derive(Default)]
struct BridgeStatus {
    bvid: String,
    title: String,
    lang: String,
    line_count: usize,
    updated_at: Option<Instant>,
}

#[derive(Deserialize)]
struct IncomingPayload {
    #[serde(default)]
    bvid: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    lang: String,
    #[serde(default)]
    lines: Vec<SubtitleCue>,
    #[serde(default)]
    zh_lines: Vec<SubtitleCue>,
    #[serde(default)]
    orig_lines: Vec<SubtitleCue>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SubtitleCue {
    pub from: f64,
    #[serde(default)]
    pub to: f64,
    pub text: String,
}

pub fn spawn_bilibili_bridge(
    rt: &tokio::runtime::Runtime,
    enabled: bool,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) -> tokio::task::JoinHandle<()> {
    let tx = tx.clone();
    rt.spawn(async move {
        if !enabled {
            return;
        }
        let addr = format!("127.0.0.1:{BRIDGE_PORT}");
        let listener = match TcpListener::bind(&addr).await {
            Ok(l) => {
                info!(address = %addr, "bilibili subtitle bridge listening");
                l
            }
            Err(error) => {
                warn!(%error, address = %addr, "could not bind bilibili subtitle bridge");
                return;
            }
        };
        let status = Arc::new(Mutex::new(BridgeStatus::default()));
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let tx = tx.clone();
            let status = Arc::clone(&status);
            tokio::spawn(async move {
                let _ = handle_connection(stream, &tx, &status).await;
            });
        }
    })
}

async fn handle_connection(
    mut stream: TcpStream,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
    status: &Arc<Mutex<BridgeStatus>>,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut header_end = None;
    let mut content_len = 0usize;

    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none()
            && let Some(pos) = find_header_end(&buf)
        {
            header_end = Some(pos);
            content_len = parse_content_length(&buf[..pos]);
            if pos + content_len > MAX_REQUEST_BYTES {
                send_response(
                    &mut stream,
                    "413 Payload Too Large",
                    "application/json; charset=utf-8",
                    r#"{"ok":false,"error":"payload too large"}"#,
                )
                .await?;
                return Ok(());
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_len
        {
            break;
        }
        if buf.len() > MAX_REQUEST_BYTES {
            return Ok(());
        }
    }

    let Some(end) = header_end else {
        return Ok(());
    };
    let head = String::from_utf8_lossy(&buf[..end]);
    let mut req_line = head.lines().next().unwrap_or_default().split_whitespace();
    let method = req_line.next().unwrap_or_default();
    let raw_path = req_line.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");
    let body = &buf[end..buf.len().min(end + content_len)];

    match (method, path) {
        ("OPTIONS", _) => {
            send_response(
                &mut stream,
                "204 No Content",
                "text/plain; charset=utf-8",
                "",
            )
            .await
        }
        ("GET", "/") | ("GET", "/index.html") => {
            send_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                ONBOARDING_HTML,
            )
            .await
        }
        ("GET", "/bilibili.user.js") => {
            send_response(
                &mut stream,
                "200 OK",
                "text/javascript; charset=utf-8",
                BILIBILI_USERSCRIPT,
            )
            .await
        }
        ("GET", "/api/status") => {
            let payload = {
                let s = status.lock().unwrap_or_else(|e| e.into_inner());
                let ago = s.updated_at.map(|t| t.elapsed().as_secs());
                serde_json::json!({
                    "ok": true,
                    "connected": ago.is_some_and(|secs| secs < 300),
                    "bvid": s.bvid,
                    "title": s.title,
                    "lang": s.lang,
                    "line_count": s.line_count,
                    "updated_ago_s": ago,
                })
                .to_string()
            };
            send_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &payload,
            )
            .await
        }
        ("POST", "/api/subtitles") => match serde_json::from_slice::<IncomingPayload>(body) {
            Ok(incoming) => {
                let line_count = incoming
                    .zh_lines
                    .len()
                    .max(incoming.orig_lines.len())
                    .max(incoming.lines.len());
                {
                    let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
                    s.bvid.clone_from(&incoming.bvid);
                    s.title.clone_from(&incoming.title);
                    s.lang.clone_from(&incoming.lang);
                    s.line_count = line_count;
                    s.updated_at = Some(Instant::now());
                }
                let _ = tx.send(AsyncMsg::BilibiliSubtitles(BilibiliPayload {
                    title: incoming.title,
                    artist: incoming.artist,
                    duration_s: incoming.duration,
                    lines: incoming.lines,
                    zh_lines: incoming.zh_lines,
                    orig_lines: incoming.orig_lines,
                }));
                send_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    r#"{"ok":true}"#,
                )
                .await
            }
            Err(_) => {
                send_response(
                    &mut stream,
                    "400 Bad Request",
                    "application/json; charset=utf-8",
                    r#"{"ok":false,"error":"invalid json"}"#,
                )
                .await
            }
        },
        _ => {
            send_response(
                &mut stream,
                "404 Not Found",
                "text/plain; charset=utf-8",
                "Not Found",
            )
            .await
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn parse_content_length(header: &[u8]) -> usize {
    let text = String::from_utf8_lossy(header);
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
            && let Ok(n) = v.trim().parse::<usize>()
        {
            return n;
        }
    }
    0
}

async fn send_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
}

pub fn merge_bilingual(orig: &[SubtitleCue], zh: &[SubtitleCue]) -> Vec<SubtitleCue> {
    let mut out = Vec::with_capacity(orig.len());
    for o in orig {
        let o_text = o.text.trim();
        if o_text.is_empty() {
            continue;
        }
        let best_zh = zh
            .iter()
            .filter(|z| !z.text.trim().is_empty())
            .min_by(|a, b| (a.from - o.from).abs().total_cmp(&(b.from - o.from).abs()))
            .filter(|z| (z.from - o.from).abs() <= 1.5);
        let text = match best_zh {
            Some(z) if z.text.trim() != o_text => format!("{o_text} · {}", z.text.trim()),
            _ => o_text.to_string(),
        };
        out.push(SubtitleCue {
            from: o.from,
            to: o.to,
            text,
        });
    }
    out
}

pub fn subtitles_to_track(mut cues: Vec<SubtitleCue>) -> Option<LyricsTrack> {
    cues.retain(|c| c.from.is_finite() && c.from >= 0.0 && !c.text.trim().is_empty());
    if cues.is_empty() {
        return None;
    }
    cues.sort_by(|a, b| a.from.total_cmp(&b.from));
    let mut lines = Vec::with_capacity(cues.len() + 8);
    for i in 0..cues.len() {
        let cue = &cues[i];
        let text = cue.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        lines.push(LyricLine {
            time_s: cue.from.max(0.0),
            text,
        });
        let end_s = if cue.to.is_finite() && cue.to > cue.from {
            cue.to
        } else {
            cue.from + 4.0
        };
        let next_start = cues.get(i + 1).map(|n| n.from);
        if next_start.is_none_or(|ns| ns - end_s > 2.2) {
            lines.push(LyricLine {
                time_s: end_s + 0.15,
                text: String::new(),
            });
        }
    }
    (!lines.is_empty()).then_some(LyricsTrack {
        lines,
        duration_s: 0.0,
    })
}

pub fn is_bilibili_session(app_id: &str, title: &str) -> bool {
    let app = app_id.to_lowercase();
    let ttl = title.to_lowercase();
    app.contains("bilibili") || ttl.contains("bilibili") || ttl.contains("哔哩哔哩")
}

pub fn normalize_title_match(title: &str) -> String {
    let stripped = title
        .replace("_哔哩哔哩_bilibili", "")
        .replace("- 哔哩哔哩", "")
        .replace(" - bilibili", "")
        .replace(" - Bilibili", "");
    stripped
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub fn titles_match(smtc_title: &str, bridge_title: &str) -> bool {
    let a = normalize_title_match(smtc_title);
    let b = normalize_title_match(bridge_title);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b || a.contains(&b) || b.contains(&a)
}

/// Clean noisy Bilibili video titles (e.g. `【Hi-Res】周杰伦《晴天》4K MV_哔哩哔哩_bilibili`)
/// into `(song_title, artist_hint)` suitable for music lyrics lookup.
pub fn clean_bilibili_title(raw_title: &str, raw_artist: &str) -> (String, String) {
    static BRACKETS: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"【[^】]*】|\[[^\]]*\]|\([^)]*(?:MV|mv|Live|LIVE|4K|4k|60帧|Hi-Res|FLAC|无损|官方|完整版|歌词|纯享|现场|高音质|音质)[^)]*\)").unwrap()
    });
    static GUILLEMET: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"《([^》]+)》").unwrap());
    static SUFFIX: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"(?i)(?:_哔哩哔哩_bilibili|\s*[-–—]\s*哔哩哔哩|\s*[-–—]\s*bilibili)$").unwrap()
    });
    static NOISE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:4k|8k|60fps|hi-res|flac|official\s*mv|mv|live)\b|60帧|无损音质|无损|完整版|纯享版|官方版|歌词版|现场版").unwrap()
    });

    let base = SUFFIX.replace(raw_title.trim(), "").to_string();
    let cleaned = BRACKETS.replace_all(&base, " ");
    let cleaned = NOISE.replace_all(&cleaned, " ");
    let compact = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");

    if let Some(cap) = GUILLEMET.captures(&compact) {
        let song = cap[1].trim().to_string();
        let rest = GUILLEMET
            .replace(&compact, " ")
            .trim()
            .trim_matches(|c: char| matches!(c, '-' | '–' | '—' | '/' | '|' | '·' | ':' | '：'))
            .trim()
            .to_string();
        let artist = if !rest.is_empty() && rest.chars().count() <= 24 {
            rest
        } else {
            raw_artist.trim().to_string()
        };
        return (song, artist);
    }

    if let Some((left, right)) = compact.split_once(" - ") {
        let l = left.trim();
        let r = right.trim();
        if !l.is_empty() && !r.is_empty() {
            return (r.to_string(), l.to_string());
        }
    }

    (compact.trim().to_string(), raw_artist.trim().to_string())
}

const BILIBILI_USERSCRIPT: &str = r#"// ==UserScript==
// @name         Wisland 灵动岛 B 站字幕桥接
// @namespace    https://github.com/wisland-rs
// @version      1.3.0
// @description  自动开启 B 站视频字幕并将 CC/AI 字幕（支持中/外/双语）实时同步到 Wisland 灵动岛
// @match        https://www.bilibili.com/*
// @grant        GM_xmlhttpRequest
// @grant        unsafeWindow
// @grant        window.onurlchange
// @connect      127.0.0.1
// @connect      aisubtitle.hdslb.com
// @connect      i0.hdslb.com
// @connect      api.bilibili.com
// @run-at       document-start
// ==/UserScript==

(function () {
  'use strict';

  const BRIDGE = 'http://127.0.0.1:18771/api/subtitles';
  const PAGE = typeof unsafeWindow !== 'undefined' ? unsafeWindow : window;
  const cachedSubtitlesByCid = new Map();
  let lastKey = '';
  let lastAutoEnableKey = '';
  let timer = null;

  // Intercept Bilibili player's own WBI-signed /x/player/wbi/v2 responses so AI subtitles
  // are always captured reliably without needing to re-sign WBI.
  function capturePlayerV2(url, text) {
    try {
      if (typeof url !== 'string' || !url.includes('/x/player/')) return;
      const cidMatch = url.match(/[?&]cid=(\d+)/);
      const json = JSON.parse(text);
      const subs = json && json.data && json.data.subtitle && json.data.subtitle.subtitles;
      if (cidMatch && Array.isArray(subs)) {
        cachedSubtitlesByCid.set(Number(cidMatch[1]), subs);
        scheduleSync(300);
      }
    } catch (_) {}
  }

  try {
    const origFetch = PAGE.fetch;
    if (typeof origFetch === 'function') {
      PAGE.fetch = function (...args) {
        const url = typeof args[0] === 'string' ? args[0] : (args[0] && args[0].url) || '';
        const p = origFetch.apply(this, args);
        if (url.includes('/x/player/')) {
          p.then((res) => res.clone().text().then((t) => capturePlayerV2(url, t))).catch(() => {});
        }
        return p;
      };
    }
    const origOpen = PAGE.XMLHttpRequest && PAGE.XMLHttpRequest.prototype.open;
    const origSend = PAGE.XMLHttpRequest && PAGE.XMLHttpRequest.prototype.send;
    if (origOpen && origSend) {
      PAGE.XMLHttpRequest.prototype.open = function (method, url) {
        this.__wislandUrl = typeof url === 'string' ? url : '';
        return origOpen.apply(this, arguments);
      };
      PAGE.XMLHttpRequest.prototype.send = function () {
        if (this.__wislandUrl && this.__wislandUrl.includes('/x/player/')) {
          this.addEventListener('load', () => {
            if (typeof this.responseText === 'string') {
              capturePlayerV2(this.__wislandUrl, this.responseText);
            }
          });
        }
        return origSend.apply(this, arguments);
      };
    }
  } catch (_) {}

  function gmFetchJson(url) {
    return new Promise((resolve, reject) => {
      GM_xmlhttpRequest({
        method: 'GET',
        url,
        onload: (res) => {
          try { resolve(JSON.parse(res.responseText)); } catch (e) { reject(e); }
        },
        onerror: reject,
        ontimeout: reject,
        timeout: 10000,
      });
    });
  }

  function postBridge(payload) {
    GM_xmlhttpRequest({
      method: 'POST',
      url: BRIDGE,
      headers: { 'Content-Type': 'application/json' },
      data: JSON.stringify(payload),
      timeout: 5000,
      onerror: () => {},
    });
  }

  function autoEnablePlayerSubtitle(key, preferredLan) {
    if (lastAutoEnableKey === key) return;
    let attempts = 0;
    const tryEnable = () => {
      attempts += 1;
      const items = Array.from(document.querySelectorAll('.bpx-player-ctrl-subtitle-language-item'));
      if (!items.length) {
        if (attempts < 8) setTimeout(tryEnable, 600);
        return;
      }
      lastAutoEnableKey = key;
      const closeBtn = document.querySelector('.bpx-player-ctrl-subtitle-close-switch');
      const isOff = closeBtn && closeBtn.classList.contains('bpx-state-active');
      const anyActive = items.some((el) => el.classList.contains('bpx-state-active'));
      if (!isOff && anyActive) return;

      const target = (preferredLan && items.find((el) => el.getAttribute('data-lan') === preferredLan))
        || items.find((el) => ['zh-CN', 'zh-Hans', 'zh-Hant', 'ai-zh', 'en-US', 'en', 'ai-en', 'ja', 'ai-ja', 'ko', 'ai-ko'].includes(el.getAttribute('data-lan')))
        || items[0];
      if (target) target.click();
    };
    setTimeout(tryEnable, 700);
  }

  async function resolveVideoMeta() {
    const qs = new URLSearchParams(location.search);
    const state = PAGE.__INITIAL_STATE__ || {};
    const vd = state.videoData || {};
    const pInfo = (PAGE.player && typeof PAGE.player.getVideoInfo === 'function')
      ? (PAGE.player.getVideoInfo() || {})
      : {};

    const bvid = qs.get('bvid')
      || (location.pathname.match(/BV[0-9A-Za-z]+/) || [''])[0]
      || pInfo.bvid
      || state.bvid
      || vd.bvid
      || '';
    if (!bvid) return null;

    const p = Number(qs.get('p') || state.p || 1);
    const pages = Array.isArray(vd.pages) ? vd.pages : [];
    const pageObj = pages[p - 1] || pages[0] || {};
    const sameBvid = (vd.bvid === bvid || state.bvid === bvid);
    let cid = Number(pInfo.cid || (sameBvid ? (pageObj.cid || state.cid || vd.cid) : 0) || 0);
    let title = (sameBvid && vd.title)
      || document.title.replace(/_哔哩哔哩_bilibili$/, '').replace(/\s*-\s*哔哩哔哩$/, '').trim();
    let artist = (sameBvid && vd.owner && vd.owner.name) || '';
    const videoEl = document.querySelector('video');
    let duration = (videoEl && Number.isFinite(videoEl.duration) && videoEl.duration > 0)
      ? videoEl.duration
      : Number((sameBvid && (pageObj.duration || vd.duration)) || 0);

    if (!cid || !sameBvid) {
      try {
        const res = await fetch(
          `https://api.bilibili.com/x/web-interface/view?bvid=${encodeURIComponent(bvid)}`,
          { credentials: 'include' }
        );
        if (res.ok) {
          const json = await res.json();
          const d = json && json.data;
          if (d) {
            const dPages = Array.isArray(d.pages) ? d.pages : [];
            const dPage = dPages[p - 1] || dPages[0] || {};
            cid = Number(dPage.cid || d.cid || cid || 0);
            if (d.title) title = d.title;
            if (d.owner && d.owner.name) artist = d.owner.name;
            if (!duration) duration = Number(dPage.duration || d.duration || 0);
          }
        }
      } catch (_) {}
    }

    if (!cid) return null;
    return { bvid, cid, title, artist, duration };
  }

  function pickTracks(list) {
    if (!Array.isArray(list) || !list.length) return { zh: null, orig: null, fallback: null };
    const zhCodes = ['zh-CN', 'zh-Hans', 'zh-Hant', 'ai-zh'];
    const origCodes = ['en-US', 'en', 'ai-en', 'ja', 'ai-ja', 'ko', 'ai-ko'];
    let zh = null;
    for (const code of zhCodes) {
      const hit = list.find((s) => s.lan === code && s.subtitle_url);
      if (hit) { zh = hit; break; }
    }
    let orig = null;
    for (const code of origCodes) {
      const hit = list.find((s) => s.lan === code && s.subtitle_url);
      if (hit) { orig = hit; break; }
    }
    if (!orig) {
      orig = list.find((s) => s.subtitle_url && !zhCodes.includes(s.lan)) || null;
    }
    const fallback = zh || orig || list.find((s) => s.subtitle_url) || null;
    return { zh, orig, fallback };
  }

  async function fetchTrackLines(track) {
    if (!track || !track.subtitle_url) return [];
    let subUrl = track.subtitle_url;
    if (subUrl.startsWith('//')) subUrl = 'https:' + subUrl;
    try {
      const data = await gmFetchJson(subUrl);
      const body = Array.isArray(data && data.body) ? data.body : [];
      return body
        .filter((item) => item && typeof item.content === 'string' && item.content.trim())
        .map((item) => ({
          from: Number(item.from) || 0,
          to: Number(item.to) || 0,
          text: item.content.trim(),
        }));
    } catch (_) {
      return [];
    }
  }

  async function fetchSubtitleMeta(bvid, cid) {
    const cached = cachedSubtitlesByCid.get(Number(cid));
    if (Array.isArray(cached) && cached.length > 0) return cached;
    const urls = [
      `https://api.bilibili.com/x/player/wbi/v2?bvid=${encodeURIComponent(bvid)}&cid=${cid}`,
      `https://api.bilibili.com/x/player/v2?bvid=${encodeURIComponent(bvid)}&cid=${cid}`,
    ];
    for (const url of urls) {
      try {
        const res = await fetch(url, { credentials: 'include' });
        if (!res.ok) continue;
        const json = await res.json();
        const subs = json && json.data && json.data.subtitle && json.data.subtitle.subtitles;
        if (Array.isArray(subs) && subs.length > 0) return subs;
      } catch (_) {}
    }
    return [];
  }

  async function syncNow(force) {
    if (!location.pathname.startsWith('/video/') && !location.pathname.startsWith('/list/')) {
      return;
    }
    const meta = await resolveVideoMeta();
    if (!meta || !meta.bvid || !meta.cid) return;
    const key = `${meta.bvid}:${meta.cid}`;
    if (!force && key === lastKey) return;

    const subs = await fetchSubtitleMeta(meta.bvid, meta.cid);
    const { zh, orig, fallback } = pickTracks(subs);
    lastKey = key;

    if (!fallback) {
      postBridge({
        bvid: meta.bvid,
        title: meta.title,
        artist: meta.artist,
        duration: meta.duration,
        lang: '',
        lines: [],
        zh_lines: [],
        orig_lines: [],
      });
      return;
    }

    autoEnablePlayerSubtitle(key, fallback.lan);

    const [zh_lines, orig_lines] = await Promise.all([
      fetchTrackLines(zh),
      fetchTrackLines(orig),
    ]);
    const lines = zh_lines.length ? zh_lines : orig_lines;
    const langs = [zh && (zh.lan_doc || zh.lan), orig && (orig.lan_doc || orig.lan)].filter(Boolean);
    postBridge({
      bvid: meta.bvid,
      title: meta.title,
      artist: meta.artist,
      duration: meta.duration,
      lang: langs.join(' + '),
      lines,
      zh_lines,
      orig_lines,
    });
  }

  function scheduleSync(delay) {
    clearTimeout(timer);
    timer = setTimeout(() => syncNow(false), delay || 800);
  }

  if (window.onurlchange === null) {
    window.addEventListener('urlchange', () => scheduleSync(800));
  }
  window.addEventListener('popstate', () => scheduleSync(800));
  setInterval(() => syncNow(false), 2000);
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', () => scheduleSync(900));
  } else {
    scheduleSync(900);
  }
})();
"#;

const ONBOARDING_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Wisland 灵动岛 · B 站字幕桥接安装</title>
<style>
  :root {
    --bg: #f3f3f3; --card: #ffffff; --text: #1c1c1c; --sub: #5f6368;
    --border: rgba(0,0,0,0.08); --accent: #0067c0; --accent-hover: #005a9e;
    --ok: #107c10; --warn: #9a6700;
  }
  @media (prefers-color-scheme: dark) {
    :root {
      --bg: #1c1c1c; --card: #272727; --text: #f3f3f3; --sub: #a6a6a6;
      --border: rgba(255,255,255,0.08); --accent: #60cdff; --accent-hover: #4cc2ff;
      --ok: #6ccb5f; --warn: #fce100;
    }
  }
  * { box-sizing: border-box; }
  body {
    margin: 0; font-family: "Segoe UI Variable Text", "Microsoft YaHei UI", sans-serif;
    background: var(--bg); color: var(--text); display: flex; justify-content: center;
    padding: 40px 20px; line-height: 1.6;
  }
  .wrap { width: 100%; max-width: 680px; }
  h1 { font-size: 26px; font-weight: 600; margin: 0 0 8px; }
  .lead { color: var(--sub); margin: 0 0 24px; font-size: 14px; }
  .card {
    background: var(--card); border: 1px solid var(--border); border-radius: 10px;
    padding: 18px 20px; margin-bottom: 14px;
  }
  .status { display: flex; align-items: center; gap: 10px; font-size: 14px; }
  .dot { width: 10px; height: 10px; border-radius: 50%; background: var(--warn); flex: none; }
  .dot.ok { background: var(--ok); }
  .step-title { font-size: 15px; font-weight: 600; margin: 0 0 6px; }
  .step-desc { font-size: 13px; color: var(--sub); margin: 0 0 12px; }
  .btn-row { display: flex; flex-wrap: wrap; gap: 10px; }
  a.btn {
    display: inline-block; padding: 9px 18px; border-radius: 6px; text-decoration: none;
    font-size: 14px; font-weight: 600; transition: opacity .15s;
  }
  a.btn.primary { background: var(--accent); color: #fff; }
  @media (prefers-color-scheme: dark) { a.btn.primary { color: #111; } }
  a.btn.primary:hover { background: var(--accent-hover); }
  a.btn.secondary {
    background: transparent; color: var(--text); border: 1px solid var(--border);
  }
  a.btn.secondary:hover { opacity: 0.8; }
  code { font-family: "Cascadia Mono", Consolas, monospace; font-size: 12px; }
</style>
</head>
<body>
<div class="wrap">
  <h1>Wisland 灵动岛 · B 站字幕与歌词桥接</h1>
  <p class="lead">安装一次浏览器脚本后，B 站视频的 CC/AI 字幕会自动同步到灵动岛；即使把浏览器最小化在后台，也能实时滚动看字幕（无字幕的音乐视频会自动清洗歌名匹配歌词）。</p>

  <div class="card">
    <div class="status">
      <span id="dot" class="dot"></span>
      <span id="status-text">正在检测本地桥接状态…</span>
    </div>
  </div>

  <div class="card">
    <div class="step-title">第 1 步：确保浏览器已安装脚本管理器（如已安装可跳过）</div>
    <p class="step-desc">推荐 ScriptCat（脚本猫）或 Tampermonkey（篡改猴），支持 Edge / Chrome。</p>
    <div class="btn-row">
      <a class="btn secondary" target="_blank" rel="noopener" href="https://microsoftedge.microsoft.com/addons/detail/scriptcat/liilgpjgabokdklappibcjfablkpcekh">Edge 安装脚本猫</a>
      <a class="btn secondary" target="_blank" rel="noopener" href="https://chromewebstore.google.com/detail/scriptcat/ndcooeababalnlpkfedmmbbbgkljhpjf">Chrome 安装脚本猫</a>
      <a class="btn secondary" target="_blank" rel="noopener" href="https://www.tampermonkey.net/">Tampermonkey 官网</a>
    </div>
  </div>

  <div class="card">
    <div class="step-title">第 2 步：一键安装 Wisland B 站字幕脚本</div>
    <p class="step-desc">点击下方按钮后，脚本管理器会自动弹出安装确认页，点击“安装”即可完成。</p>
    <div class="btn-row">
      <a class="btn primary" href="/bilibili.user.js">一键安装 B 站字幕脚本 (.user.js)</a>
    </div>
  </div>

  <div class="card">
    <div class="step-title">第 3 步：打开任意 B 站视频体验</div>
    <p class="step-desc">打开或刷新任意 B 站视频页面，脚本会自动将字幕推送到 <code>127.0.0.1:18771</code>；本页面上方状态栏会立刻变成绿色「已连接」。</p>
  </div>
</div>
<script>
async function poll() {
  try {
    const r = await fetch('/api/status');
    const d = await r.json();
    const dot = document.getElementById('dot');
    const txt = document.getElementById('status-text');
    if (d.connected) {
      dot.className = 'dot ok';
      const subInfo = d.line_count > 0 ? `已同步 ${d.line_count} 条字幕 (${d.lang || '默认'})` : '当前视频无字幕（已启用歌名歌词兜底）';
      txt.textContent = `已连接 · ${d.title || d.bvid} · ${subInfo}`;
    } else {
      dot.className = 'dot';
      txt.textContent = '本地桥接已就绪（127.0.0.1:18771），等待 B 站视频页面接入…';
    }
  } catch (_) {}
}
poll();
setInterval(poll, 2500);
</script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_noisy_bilibili_song_titles() {
        assert_eq!(
            clean_bilibili_title(
                "【Hi-Res】周杰伦《晴天》4K 60帧无损音质_哔哩哔哩_bilibili",
                "音乐搬运"
            ),
            ("晴天".into(), "周杰伦".into())
        );
        assert_eq!(
            clean_bilibili_title("YOASOBI - アイドル (Official MV) - 哔哩哔哩", "YOASOBI"),
            ("アイドル".into(), "YOASOBI".into())
        );
        assert_eq!(
            clean_bilibili_title("[纯享版] 《孤勇者》完整版_哔哩哔哩_bilibili", "陈奕迅"),
            ("孤勇者".into(), "陈奕迅".into())
        );
    }

    #[test]
    fn converts_subtitle_cues_with_silence_gaps() {
        let track = subtitles_to_track(vec![
            SubtitleCue {
                from: 10.0,
                to: 12.0,
                text: "第二句".into(),
            },
            SubtitleCue {
                from: 1.0,
                to: 3.0,
                text: "第一句\n换行".into(),
            },
        ])
        .unwrap();
        assert_eq!(track.line_at(1.5).map(|(_, t)| t), Some("第一句 换行"));
        // Long gap between 3.0 and 10.0 clears the previous subtitle cleanly.
        assert_eq!(track.line_at(5.0).map(|(_, t)| t), Some(""));
        assert_eq!(track.line_at(10.5).map(|(_, t)| t), Some("第二句"));
        assert_eq!(track.line_at(15.0).map(|(_, t)| t), Some(""));
    }

    #[test]
    fn matches_smtc_and_bridge_titles_loosely() {
        assert!(titles_match(
            "【Hi-Res】周杰伦《晴天》_哔哩哔哩_bilibili",
            "【Hi-Res】周杰伦《晴天》"
        ));
        assert!(!titles_match("另一首歌", "晴天"));
    }

    #[test]
    fn switches_between_zh_original_and_bilingual_modes() {
        let payload = BilibiliPayload {
            title: "Test Song".into(),
            artist: "Artist".into(),
            duration_s: 120.0,
            lines: vec![],
            zh_lines: vec![SubtitleCue {
                from: 2.1,
                to: 4.0,
                text: "你好世界".into(),
            }],
            orig_lines: vec![SubtitleCue {
                from: 2.0,
                to: 4.0,
                text: "Hello world".into(),
            }],
        };
        assert_eq!(
            payload
                .build_track(SubtitleMode::Zh)
                .unwrap()
                .line_at(2.5)
                .map(|(_, t)| t),
            Some("你好世界")
        );
        assert_eq!(
            payload
                .build_track(SubtitleMode::Original)
                .unwrap()
                .line_at(2.5)
                .map(|(_, t)| t),
            Some("Hello world")
        );
        assert_eq!(
            payload
                .build_track(SubtitleMode::Bilingual)
                .unwrap()
                .line_at(2.5)
                .map(|(_, t)| t),
            Some("Hello world · 你好世界")
        );
    }
}
