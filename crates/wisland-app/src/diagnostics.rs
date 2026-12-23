use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Local;
use serde_json::Value;
use tracing_subscriber::fmt::MakeWriter;
use wisland_core::config::Config;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024; // 2 MB per file, max 3 files (~6 MB cap)

#[derive(Clone)]
pub struct RollingLogWriter {
    inner: Arc<Mutex<RollingState>>,
}

struct RollingState {
    dir: PathBuf,
    file: Option<File>,
    written: u64,
}

impl RollingLogWriter {
    pub fn new(logs_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&logs_dir);
        let active = logs_dir.join("wisland.log");
        let existing_len = fs::metadata(&active).map(|m| m.len()).unwrap_or(0);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active)
            .ok();
        Self {
            inner: Arc::new(Mutex::new(RollingState {
                dir: logs_dir,
                file,
                written: existing_len,
            })),
        }
    }

    fn write_bytes(&self, buf: &[u8]) -> io::Result<usize> {
        let Ok(mut st) = self.inner.lock() else {
            return Ok(buf.len());
        };
        if st.written + buf.len() as u64 > MAX_LOG_BYTES {
            st.rotate();
        }
        if let Some(file) = st.file.as_mut() {
            let n = file.write(buf)?;
            st.written += n as u64;
            Ok(n)
        } else {
            Ok(buf.len())
        }
    }
}

impl RollingState {
    fn rotate(&mut self) {
        self.file = None;
        let active = self.dir.join("wisland.log");
        let rot1 = self.dir.join("wisland.1.log");
        let rot2 = self.dir.join("wisland.2.log");
        let _ = fs::remove_file(&rot2);
        let _ = fs::rename(&rot1, &rot2);
        let _ = fs::rename(&active, &rot1);
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&active)
            .ok();
        self.written = 0;
    }
}

pub struct RollingLogGuard(RollingLogWriter);

impl Write for RollingLogGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_bytes(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for RollingLogWriter {
    type Writer = RollingLogGuard;

    fn make_writer(&'a self) -> Self::Writer {
        RollingLogGuard(self.clone())
    }
}

pub fn logs_dir(base_dir: &Path) -> PathBuf {
    base_dir.join("logs")
}

pub fn init_logging(base_dir: &Path, console_attached: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    if console_attached {
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
    } else {
        let writer = RollingLogWriter::new(logs_dir(base_dir));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(writer)
            .try_init();
    }
}

pub fn install_panic_hook(base_dir: PathBuf) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = logs_dir(&base_dir);
        let _ = fs::create_dir_all(&dir);
        let stamp = Local::now().format("%Y%m%d-%H%M%S");
        let crash_path = dir.join(format!("crash-{stamp}.log"));
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<non-string panic payload>".into());
        let backtrace = std::backtrace::Backtrace::capture();
        let report = format!(
            "Wisland Crash Report\n\
             ====================\n\
             Version : {}\n\
             Time    : {}\n\
             OS/Arch : {} / {}\n\
             Thread  : {}\n\
             Location: {}\n\
             Message : {}\n\n\
             Backtrace:\n{}\n",
            env!("CARGO_PKG_VERSION"),
            Local::now().to_rfc3339(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            thread_name,
            location,
            payload,
            backtrace,
        );
        let _ = fs::write(&crash_path, report);
        prev(info);
    }));
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("key")
        || lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("cookie")
        || lower.contains("auth")
}

fn sanitize_text(text: &str) -> String {
    static URL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)[a-z][a-z0-9+.-]*://[^\s"<>]+"#).unwrap()
    });
    static SECRET: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)\b(?:token|api[_-]?key|secret|passw(?:or)?d|cookie|authorization|auth|signature|key)["']?\s*[:=]|\bbearer\s+"#).unwrap()
    });
    let clean = URL.replace_all(text, "[URL]");
    // Omit the whole affected line: quoted values and headers can contain spaces.
    if SECRET.is_match(&clean) {
        "[REDACTED]".into()
    } else {
        clean.into_owned()
    }
}

pub fn sanitize_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if is_sensitive_key(k) {
                    match v {
                        Value::String(s) if !s.trim().is_empty() => {
                            out.insert(k.clone(), Value::String("[REDACTED]".into()));
                        }
                        Value::Null | Value::String(_) => {
                            out.insert(k.clone(), v.clone());
                        }
                        _ => {
                            out.insert(k.clone(), Value::String("[REDACTED]".into()));
                        }
                    }
                } else {
                    out.insert(k.clone(), sanitize_json(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(sanitize_json).collect()),
        Value::String(s) => Value::String(sanitize_text(s)),
        other => other.clone(),
    }
}

pub fn export_diagnostics(config: &Config, base_dir: &Path) -> Result<PathBuf, String> {
    let dir = logs_dir(base_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建日志目录：{e}"))?;
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    let out_path = dir.join(format!("diagnostics-{stamp}.txt"));

    let sanitized = sanitize_json(config.raw());
    let cfg_pretty = serde_json::to_string_pretty(&sanitized).unwrap_or_else(|_| "{}".into());

    let log_tail = fs::read_to_string(dir.join("wisland.log"))
        .map(|content| {
            let lines: Vec<&str> = content.lines().collect();
            let start = lines.len().saturating_sub(120);
            lines[start..]
                .iter()
                .map(|line| sanitize_text(line))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_else(|_| "(暂无运行日志)".into());

    let crashes: Vec<String> = fs::read_dir(&dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("crash-").then_some(name)
        })
        .collect();

    let report = format!(
        "Wisland 诊断报告（已自动脱敏）\n\
         ========================================\n\
         版本     : {}\n\
         导出时间 : {}\n\
         系统架构 : {} / {}\n\
         崩溃记录 : {}\n\n\
         --- 脱敏配置 ---\n\
         {}\n\n\
         --- 最近运行日志（最多 120 行）---\n\
         {}\n",
        env!("CARGO_PKG_VERSION"),
        Local::now().to_rfc3339(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        if crashes.is_empty() {
            "无".into()
        } else {
            crashes.join(", ")
        },
        cfg_pretty,
        log_tail,
    );

    fs::write(&out_path, report).map_err(|e| format!("写入诊断报告失败：{e}"))?;
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exported_report_hides_url_credentials_and_log_secrets() {
        let dir = std::env::temp_dir().join(format!("wisland-report-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(logs_dir(&dir)).unwrap();
        fs::write(logs_dir(&dir).join("wisland.log"),
            "normal line hotkey=Ctrl+Alt+I page_key=home\nGET https://example.org/?token=LEAK1\nAuthorization: Bearer LEAK2\napi_key = LEAK3\nkey=LEAK6").unwrap();
        let mut cfg = Config::default();
        cfg.set(
            "media.lyrics_custom_url",
            json!("https://me:LEAK4@example.org/?key=LEAK5"),
        );
        let report = fs::read_to_string(export_diagnostics(&cfg, &dir).unwrap()).unwrap();
        assert!(
            report.contains("normal line hotkey=Ctrl+Alt+I page_key=home")
                && !report.contains("LEAK")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sanitizes_nested_secrets_without_touching_normal_fields() {
        let input = json!({
            "island": { "theme": "auto", "scale": 1.0 },
            "weather": { "api_key": "owm-secret-123", "city": "北京" },
            "knowledge": { "token": "tok-xyz", "ssh_key": "C:/id_ed25519", "vault": "E:/vault" },
            "stocks": { "research": { "api_token": "abc", "api_url": "https://example.com" } },
            "empty_secret": ""
        });
        let out = sanitize_json(&input);
        assert_eq!(out["island"]["theme"], "auto");
        assert_eq!(out["weather"]["city"], "北京");
        assert_eq!(out["weather"]["api_key"], "[REDACTED]");
        assert_eq!(out["knowledge"]["token"], "[REDACTED]");
        assert_eq!(out["knowledge"]["ssh_key"], "[REDACTED]");
        assert_eq!(out["stocks"]["research"]["api_token"], "[REDACTED]");
        assert_eq!(out["empty_secret"], "");
    }

    #[test]
    fn rolling_log_writer_creates_and_writes_log_file() {
        let dir = std::env::temp_dir().join(format!("wisland_log_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let writer = RollingLogWriter::new(dir.clone());
        let mut guard = writer.make_writer();
        writeln!(guard, "hello wisland diagnostics").unwrap();
        drop(guard);
        let text = fs::read_to_string(dir.join("wisland.log")).unwrap();
        assert!(text.contains("hello wisland diagnostics"));
        let _ = fs::remove_dir_all(&dir);
    }
}
