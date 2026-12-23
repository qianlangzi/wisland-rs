use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(
        h_named_pipe: *mut std::ffi::c_void,
        lp_buffer: *mut std::ffi::c_void,
        n_buffer_size: u32,
        lp_bytes_read: *mut u32,
        lp_total_bytes_avail: *mut u32,
        lp_bytes_left_this_message: *mut u32,
    ) -> i32;
}

use serde_json::{Value, json};

use crate::clash_launch::{ClashEndpoint, discover_clash_endpoint};

const SKIP_GROUPS: &[&str] = &[
    "GLOBAL",
    "DIRECT",
    "REJECT",
    "REJECT-DROP",
    "PASS",
    "COMPATIBLE",
];
const GROUP_TYPES: &[&str] = &["Selector", "URLTest", "Fallback", "LoadBalance", "Relay"];
const DELAY_URL: &str = "http://www.gstatic.com/generate_204";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClashSnapshot {
    pub ok: bool,
    pub mode: String,
    pub tun: bool,
    pub up_bps: f64,
    pub down_bps: f64,
    pub group: String,
    pub node: String,
    pub nodes: Vec<String>,
    pub delay_ms: Option<u32>,
    pub sysproxy: bool,
    pub sysproxy_server: String,
    pub sub_used: u64,
    pub sub_total: u64,
}

#[derive(Clone, Debug)]
enum Transport {
    Http(ClashEndpoint),
    Pipe { path: String, secret: String },
}

#[derive(Default)]
pub struct ClashClient {
    transport: Option<Transport>,
    last_totals: Option<(Instant, u64, u64)>,
    last_proxies_at: Option<Instant>,
    last_proxy_mode: String,
    proxy_group: String,
    proxy_node: String,
    proxy_nodes: Vec<String>,
    proxy_delay: Option<u32>,
    last_sub_at: Option<Instant>,
    sub_quota: (u64, u64),
}

impl ClashClient {
    pub fn new() -> Self {
        Self::default()
    }

    fn detect(&mut self, config_dir: &Path) {
        self.transport = None;
        let endpoint = discover_clash_endpoint(config_dir);
        let secret = endpoint
            .as_ref()
            .map(|ep| ep.secret.clone())
            .unwrap_or_default();
        if let Some(ep) = endpoint
            && http_request(&ep.base_url, "GET", "/version", &ep.secret, None, 600)
                .is_ok_and(|(status, _)| status < 500)
        {
            self.transport = Some(Transport::Http(ep));
            return;
        }
        let configured_pipe = read_pipe_config(config_dir);
        if let Some(pipe) = find_clash_pipe(configured_pipe.as_deref().unwrap_or("")) {
            self.transport = Some(Transport::Pipe { path: pipe, secret });
        }
    }

    fn request(
        &mut self,
        config_dir: &Path,
        method: &str,
        path: &str,
        payload: Option<&Value>,
        timeout_ms: u64,
    ) -> Option<Value> {
        if self.transport.is_none() {
            self.detect(config_dir);
        }
        let transport = self.transport.clone()?;
        let body = payload.map(|v| serde_json::to_vec(v).unwrap_or_default());
        let resp = match &transport {
            Transport::Http(ep) => http_request(
                &ep.base_url,
                method,
                path,
                &ep.secret,
                body.as_deref(),
                timeout_ms,
            ),
            Transport::Pipe { path: pipe, secret } => {
                pipe_request(pipe, method, path, secret, body.as_deref(), timeout_ms)
            }
        };
        let Ok((status, data)) = resp else {
            self.transport = None;
            return None;
        };
        if status == 401 {
            self.transport = None;
            return None;
        }
        if status >= 400 {
            return None;
        }
        if data.is_empty() {
            return Some(Value::Null);
        }
        serde_json::from_slice(&data).ok().or(Some(Value::Null))
    }

    pub fn poll(&mut self, config_dir: &Path) -> ClashSnapshot {
        let (sysproxy, sysproxy_server) = read_sysproxy();
        let Some(conf) = self.request(config_dir, "GET", "/configs", None, 1500) else {
            self.last_totals = None;
            return ClashSnapshot {
                sysproxy,
                sysproxy_server,
                ..ClashSnapshot::default()
            };
        };
        let mode = conf
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("rule")
            .to_ascii_lowercase();
        let tun = conf
            .get("tun")
            .and_then(|t| t.get("enable"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let now = Instant::now();
        let (mut up_bps, mut down_bps) = (0.0, 0.0);
        if let Some(conn) = self.request(config_dir, "GET", "/connections", None, 1500) {
            let up_total = conn.get("uploadTotal").and_then(Value::as_u64).unwrap_or(0);
            let down_total = conn
                .get("downloadTotal")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if let Some((prev_t, prev_u, prev_d)) = self.last_totals {
                let dt = now.duration_since(prev_t).as_secs_f64().max(0.2);
                if up_total >= prev_u && down_total >= prev_d {
                    up_bps = (up_total - prev_u) as f64 / dt;
                    down_bps = (down_total - prev_d) as f64 / dt;
                }
            }
            self.last_totals = Some((now, up_total, down_total));
        }

        let need_proxies = self
            .last_proxies_at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
            || self.last_proxy_mode != mode;
        if need_proxies && let Some(data) = self.request(config_dir, "GET", "/proxies", None, 2000)
        {
            let (group, node, nodes, delay) = parse_proxies(&data, &mode);
            self.proxy_group = group;
            self.proxy_node = node;
            self.proxy_nodes = nodes;
            self.proxy_delay = delay;
            self.last_proxy_mode = mode.clone();
            self.last_proxies_at = Some(now);
        }

        if self
            .last_sub_at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.sub_quota = read_clash_subscription(config_dir);
            self.last_sub_at = Some(now);
        }

        ClashSnapshot {
            ok: true,
            mode,
            tun,
            up_bps,
            down_bps,
            group: self.proxy_group.clone(),
            node: self.proxy_node.clone(),
            nodes: self.proxy_nodes.clone(),
            delay_ms: self.proxy_delay,
            sysproxy,
            sysproxy_server,
            sub_used: self.sub_quota.0,
            sub_total: self.sub_quota.1,
        }
    }

    pub fn set_mode(&mut self, config_dir: &Path, mode: &str) -> bool {
        if !matches!(mode, "rule" | "global" | "direct") {
            return false;
        }
        let ok = self
            .request(
                config_dir,
                "PATCH",
                "/configs",
                Some(&json!({ "mode": mode })),
                2000,
            )
            .is_some();
        if ok {
            self.last_proxies_at = None;
        }
        ok
    }

    pub fn set_tun(&mut self, config_dir: &Path, enable: bool) -> bool {
        self.request(
            config_dir,
            "PATCH",
            "/configs",
            Some(&json!({ "tun": { "enable": enable } })),
            2000,
        )
        .is_some()
    }

    pub fn select_node(&mut self, config_dir: &Path, group: &str, node: &str) -> bool {
        if group.is_empty() || node.is_empty() {
            return false;
        }
        let path = format!("/proxies/{}", percent_encode(group));
        let ok = self
            .request(
                config_dir,
                "PUT",
                &path,
                Some(&json!({ "name": node })),
                2000,
            )
            .is_some();
        if ok {
            self.last_proxies_at = None;
        }
        ok
    }

    pub fn test_delay(&mut self, config_dir: &Path, node: &str) -> Option<u32> {
        if node.is_empty() {
            return None;
        }
        let path = format!(
            "/proxies/{}/delay?timeout=3000&url={}",
            percent_encode(node),
            percent_encode(DELAY_URL)
        );
        let data = self.request(config_dir, "GET", &path, None, 4500)?;
        let ms = data.get("delay").and_then(Value::as_u64)? as u32;
        self.last_proxies_at = None;
        (ms > 0).then_some(ms)
    }
}

fn parse_proxies(data: &Value, mode: &str) -> (String, String, Vec<String>, Option<u32>) {
    let Some(proxies) = data.get("proxies").and_then(Value::as_object) else {
        return (String::new(), String::new(), Vec::new(), None);
    };
    let glob = proxies.get("GLOBAL");
    let group = if mode == "global" && glob.is_some() {
        "GLOBAL".to_owned()
    } else {
        let mut candidates: Vec<&str> = glob
            .and_then(|g| g.get("all"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if candidates.is_empty() {
            candidates = proxies.keys().map(String::as_str).collect();
        }
        let selectors: Vec<&str> = candidates
            .into_iter()
            .filter(|name| {
                !SKIP_GROUPS.contains(name)
                    && proxies
                        .get(*name)
                        .and_then(|p| p.get("type"))
                        .and_then(Value::as_str)
                        == Some("Selector")
            })
            .collect();
        selectors
            .into_iter()
            .max_by_key(|name| {
                let low = name.to_ascii_lowercase();
                let preferred_name = name.contains("节点选择")
                    || name.contains("手动选择")
                    || name.contains("代理选择")
                    || name.contains("手动切换")
                    || low == "proxy"
                    || low == "proxies"
                    || low == "select"
                    || low.contains("proxy");
                let now = proxies
                    .get(*name)
                    .and_then(|p| p.get("now"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let active_proxy = !now.is_empty() && !SKIP_GROUPS.contains(&now);
                let real_nodes = proxies
                    .get(*name)
                    .and_then(|p| p.get("all"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .filter(|item| !SKIP_GROUPS.contains(item))
                            .count()
                    })
                    .unwrap_or(0);
                (preferred_name, active_proxy, real_nodes)
            })
            .unwrap_or("")
            .to_owned()
    };
    if group.is_empty() {
        return (String::new(), String::new(), Vec::new(), None);
    }
    let Some(g) = proxies.get(&group) else {
        return (String::new(), String::new(), Vec::new(), None);
    };
    let node = g
        .get("now")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let nodes: Vec<String> = g
        .get("all")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let delay = last_delay(proxies, &node, 0);
    (group, node, nodes, delay)
}

fn last_delay(proxies: &serde_json::Map<String, Value>, name: &str, depth: u8) -> Option<u32> {
    if name.is_empty() || depth >= 4 {
        return None;
    }
    let p = proxies.get(name)?;
    if let Some(hist) = p.get("history").and_then(Value::as_array)
        && let Some(last) = hist.last()
    {
        if let Some(dl) = last.get("delay").and_then(Value::as_u64)
            && dl > 0
        {
            return Some(dl as u32);
        }
        let kind = p.get("type").and_then(Value::as_str).unwrap_or("");
        if !GROUP_TYPES.contains(&kind) {
            return None;
        }
    }
    p.get("now")
        .and_then(Value::as_str)
        .and_then(|next| last_delay(proxies, next, depth + 1))
}

fn read_pipe_config(config_dir: &Path) -> Option<String> {
    for name in ["config.yaml", "clash-verge.yaml"] {
        let Ok(text) = fs::read_to_string(config_dir.join(name)) else {
            continue;
        };
        for line in text.trim_start_matches('\u{feff}').lines() {
            if line.starts_with(char::is_whitespace) {
                continue;
            }
            if let Some((k, v)) = line.split_once(':')
                && k.trim_end() == "external-controller-pipe"
            {
                let v = v.trim().trim_matches('"').trim_matches('\'');
                if !v.is_empty() {
                    return Some(v.to_owned());
                }
            }
        }
    }
    None
}

fn find_clash_pipe(configured: &str) -> Option<String> {
    let entries = fs::read_dir(r"\\.\pipe\").ok()?;
    let names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    if !configured.is_empty() {
        let base = configured.replace('/', "\\");
        let base = base.rsplit('\\').next().unwrap_or(&base);
        if names.iter().any(|n| n.eq_ignore_ascii_case(base)) {
            return Some(format!(r"\\.\pipe\{base}"));
        }
    }
    names
        .into_iter()
        .find(|n| {
            let low = n.to_ascii_lowercase();
            low.starts_with("verge-mihomo") && !low.starts_with("clash-verge-service")
        })
        .map(|n| format!(r"\\.\pipe\{n}"))
}

fn build_http_request(method: &str, path: &str, secret: &str, body: Option<&[u8]>) -> Vec<u8> {
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAccept: application/json\r\n"
    );
    if !secret.is_empty() {
        head.push_str(&format!("Authorization: Bearer {secret}\r\n"));
    }
    if let Some(b) = body {
        head.push_str("Content-Type: application/json\r\n");
        head.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    head.push_str("\r\n");
    let mut raw = head.into_bytes();
    if let Some(b) = body {
        raw.extend_from_slice(b);
    }
    raw
}

fn http_request(
    base_url: &str,
    method: &str,
    path: &str,
    secret: &str,
    body: Option<&[u8]>,
    timeout_ms: u64,
) -> std::io::Result<(u16, Vec<u8>)> {
    let host_port = base_url
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let addr: SocketAddr = host_port.parse().or_else(|_| {
        std::net::ToSocketAddrs::to_socket_addrs(&host_port)?
            .next()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad host"))
    })?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms.min(800)))?;
    let dur = Some(Duration::from_millis(timeout_ms));
    let _ = stream.set_read_timeout(dur);
    let _ = stream.set_write_timeout(dur);
    stream.write_all(&build_http_request(method, path, secret, body))?;
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    parse_http_response(&buf)
}

fn pipe_request(
    pipe: &str,
    method: &str,
    path: &str,
    secret: &str,
    body: Option<&[u8]>,
    timeout_ms: u64,
) -> std::io::Result<(u16, Vec<u8>)> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(200));
    let req = build_http_request(method, path, secret, body);
    let mut file = None;
    for attempt in 0..6u64 {
        match OpenOptions::new().read(true).write(true).open(pipe) {
            Ok(f) => {
                file = Some(f);
                break;
            }
            Err(err) if err.raw_os_error() == Some(231) => {
                if Instant::now() >= deadline {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "pipe busy",
                    ));
                }
                std::thread::sleep(Duration::from_millis(50 * (attempt + 1)));
            }
            Err(err) => return Err(err),
        }
    }
    let mut file =
        file.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::WouldBlock, "pipe busy"))?;
    file.write_all(&req)?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16384];
    let handle = file.as_raw_handle();
    loop {
        let mut avail: u32 = 0;
        let ok = unsafe {
            PeekNamedPipe(
                handle,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut avail,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            break;
        }
        if avail == 0 {
            if Instant::now() >= deadline {
                if buf.is_empty() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "pipe read timed out",
                    ));
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let to_read = (avail as usize).min(chunk.len());
        match file.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if response_complete(&buf) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    parse_http_response(&buf)
}

fn response_complete(buf: &[u8]) -> bool {
    let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..pos]);
    let body = &buf[pos + 4..];
    let lower = head.to_ascii_lowercase();
    if lower.contains("transfer-encoding: chunked") {
        return body.ends_with(b"0\r\n\r\n");
    }
    for line in lower.lines() {
        if let Some(len) = line.strip_prefix("content-length:")
            && let Ok(n) = len.trim().parse::<usize>()
        {
            return body.len() >= n;
        }
    }
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1));
    matches!(status, Some("204" | "304"))
}

fn parse_http_response(raw: &[u8]) -> std::io::Result<(u16, Vec<u8>)> {
    let pos = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "incomplete response")
        })?;
    let head = String::from_utf8_lossy(&raw[..pos]);
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad status"))?;
    let lower = head.to_ascii_lowercase();
    let body = &raw[pos + 4..];
    if lower.contains("transfer-encoding: chunked") {
        return Ok((status, dechunk(body)));
    }
    for line in lower.lines() {
        if let Some(len) = line.strip_prefix("content-length:")
            && let Ok(n) = len.trim().parse::<usize>()
        {
            return Ok((status, body[..n.min(body.len())].to_vec()));
        }
    }
    Ok((status, body.to_vec()))
}

fn dechunk(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let Some(rel) = data[i..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let line = String::from_utf8_lossy(&data[i..i + rel]);
        let size_hex = line.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        let start = i + rel + 2;
        let end = start.saturating_add(size).min(data.len());
        out.extend_from_slice(&data[start..end]);
        i = end.saturating_add(2);
    }
    out
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Parses Clash Verge `profiles.yaml` for the active subscription's `(used, total)` bytes.
pub fn read_clash_subscription(config_dir: &Path) -> (u64, u64) {
    let Ok(text) = fs::read_to_string(config_dir.join("profiles.yaml")) else {
        return (0, 0);
    };
    parse_profiles_subscription(&text)
}

#[derive(Default)]
struct Subscription {
    uid: String,
    upload: Option<u64>,
    download: Option<u64>,
    total: Option<u64>,
}

impl Subscription {
    fn quota(&self) -> Option<(u64, u64)> {
        let total = self.total.filter(|&bytes| bytes > 0)?;
        Some((self.upload?.saturating_add(self.download?), total))
    }
}

fn parse_profiles_subscription(text: &str) -> (u64, u64) {
    let parse_uid = |s: &str| s.trim().trim_matches('"').trim_matches('\'').to_owned();
    let mut current_uid = String::new();
    let mut items = Vec::new();
    let mut in_items = false;
    let mut in_extra = false;
    for raw_line in text.trim_start_matches('\u{feff}').lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();
        if indent == 0 && !trimmed.starts_with('-') {
            in_extra = false;
            if let Some(rest) = trimmed.strip_prefix("current:") {
                current_uid = parse_uid(rest);
                in_items = false;
            } else {
                in_items = trimmed.starts_with("items:");
            }
            continue;
        }
        if !in_items {
            continue;
        }
        if let Some(after_dash) = trimmed.strip_prefix('-') {
            let uid = after_dash
                .trim()
                .strip_prefix("uid:")
                .map(parse_uid)
                .unwrap_or_default();
            items.push(Subscription {
                uid,
                ..Default::default()
            });
            in_extra = false;
            continue;
        }
        let Some(last) = items.last_mut() else {
            continue;
        };
        if let Some(uid) = trimmed.strip_prefix("uid:")
            && indent <= 4
        {
            last.uid = parse_uid(uid);
            in_extra = false;
        } else if trimmed == "extra:" {
            in_extra = true;
        } else if in_extra {
            if indent <= 2 {
                in_extra = false;
            } else if let Some((k, v)) = trimmed.split_once(':') {
                let num = v
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| *n >= 0.0)
                    .map(|n| n as u64);
                match k.trim() {
                    "upload" => last.upload = num,
                    "download" => last.download = num,
                    "total" => last.total = num,
                    _ => {}
                }
            }
        }
    }
    if !current_uid.is_empty()
        && let Some(cur) = items.iter().find(|it| it.uid == current_uid)
        && let Some(q) = cur.quota()
    {
        return q;
    }
    items.iter().find_map(Subscription::quota).unwrap_or((0, 0))
}

// ---------------- Windows System Proxy (Registry + WinINet) ----------------

const HKEY_CURRENT_USER: isize = -2147483647; // 0x80000001u32 as isize
const KEY_READ: u32 = 0x20019;
const KEY_SET_VALUE: u32 = 0x0002;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        hkey: isize,
        subkey: *const u16,
        options: u32,
        sam: u32,
        result: *mut isize,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: isize,
        name: *const u16,
        reserved: *const u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        hkey: isize,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        len: u32,
    ) -> i32;
    fn RegCloseKey(hkey: isize) -> i32;
}

#[link(name = "wininet")]
unsafe extern "system" {
    fn InternetSetOptionW(
        hinternet: *mut core::ffi::c_void,
        option: u32,
        buffer: *mut core::ffi::c_void,
        len: u32,
    ) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn read_sysproxy() -> (bool, String) {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
    let mut key: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return (false, String::new());
        }
        let mut enabled: u32 = 0;
        let mut len = 4u32;
        let mut kind = 0u32;
        let en_name = wide("ProxyEnable");
        let ok_en = RegQueryValueExW(
            key,
            en_name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            (&mut enabled as *mut u32).cast(),
            &mut len,
        ) == 0;
        let mut server = String::new();
        let srv_name = wide("ProxyServer");
        let mut buf = vec![0u16; 256];
        let mut byte_len = (buf.len() * 2) as u32;
        if RegQueryValueExW(
            key,
            srv_name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut byte_len,
        ) == 0
        {
            let u16_len = (byte_len as usize / 2).min(buf.len());
            let end = buf[..u16_len]
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(u16_len);
            server = String::from_utf16_lossy(&buf[..end]);
        }
        RegCloseKey(key);
        (ok_en && enabled != 0, server)
    }
}

pub fn write_sysproxy(enable: bool, port: u16) -> bool {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
    let mut key: isize = 0;
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut key,
        ) != 0
        {
            return false;
        }
        let val: u32 = u32::from(enable);
        let en_name = wide("ProxyEnable");
        let ok = RegSetValueExW(
            key,
            en_name.as_ptr(),
            0,
            REG_DWORD,
            (&val as *const u32).cast(),
            4,
        ) == 0;
        if ok && enable {
            let srv_name = wide("ProxyServer");
            let srv_val = wide(&format!("127.0.0.1:{port}"));
            let _ = RegSetValueExW(
                key,
                srv_name.as_ptr(),
                0,
                REG_SZ,
                srv_val.as_ptr().cast(),
                (srv_val.len() * 2) as u32,
            );
        }
        RegCloseKey(key);
        if ok {
            InternetSetOptionW(std::ptr::null_mut(), 39, std::ptr::null_mut(), 0);
            InternetSetOptionW(std::ptr::null_mut(), 37, std::ptr::null_mut(), 0);
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_active_subscription_quota_from_profiles_yaml() {
        let yaml = r#"
current: uid-2
items:
  - uid: uid-1
    name: old
    extra:
      upload: 100
      download: 200
      total: 1000
  - uid: uid-2
    name: active
    extra:
      upload: 13000000000
      download: 100000000000
      total: 130000000000
"#;
        assert_eq!(
            parse_profiles_subscription(yaml),
            (113_000_000_000, 130_000_000_000)
        );
    }

    #[test]
    fn parses_zero_indented_clash_verge_profiles_yaml() {
        let yaml = "\
current: RO2yZWLyX78p
items:
- uid: Merge
  type: merge
- uid: RO2yZWLyX78p
  type: remote
  extra:
    upload: 24284215469
    download: 96647569401
    total: 139586437120
";
        assert_eq!(
            parse_profiles_subscription(yaml),
            (24_284_215_469 + 96_647_569_401, 139_586_437_120)
        );
    }

    #[test]
    fn dechunks_http_chunked_body() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        let (status, body) = parse_http_response(raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, br#"{"a":1}"#);
    }

    #[test]
    fn parse_proxies_prefers_main_selector_over_direct_rule_group() {
        let data = json!({
            "proxies": {
                "GLOBAL": {
                    "type": "Selector",
                    "now": "DIRECT",
                    "all": ["国内直连", "节点选择", "DIRECT"]
                },
                "国内直连": {
                    "type": "Selector",
                    "now": "DIRECT",
                    "all": ["DIRECT", "节点选择"]
                },
                "节点选择": {
                    "type": "Selector",
                    "now": "日本JP-HY2",
                    "all": ["日本JP-HY2", "香港HK-01", "DIRECT"]
                },
                "日本JP-HY2": {
                    "type": "Hysteria2",
                    "history": [{"delay": 129}]
                }
            }
        });
        let (group, node, nodes, delay) = parse_proxies(&data, "rule");
        assert_eq!(group, "节点选择");
        assert_eq!(node, "日本JP-HY2");
        assert_eq!(nodes.len(), 3);
        assert_eq!(delay, Some(129));
    }
}
