use std::{path::Path, process::Stdio, time::Duration};

use chrono::NaiveDate;
use serde_json::Value;
use tokio::{io::AsyncWriteExt, process::Command};
use wisland_core::config::Config;

const SCRIPT: &[u8] = include_bytes!("tradingagents_worker.py");

fn symbol(code: &str) -> Option<String> {
    let code = code.trim().to_ascii_uppercase();
    let prefix = code.get(..2)?;
    let ticker = &code[2..];
    let digits = ticker.bytes().all(|byte| byte.is_ascii_digit());
    match prefix {
        "SH" if digits && ticker.len() == 6 => Some(format!("{ticker}.SS")),
        "SZ" if digits && ticker.len() == 6 => Some(format!("{ticker}.SZ")),
        "HK" if digits && ticker.len() == 5 => {
            Some(format!("{:04}.HK", ticker.parse::<u32>().ok()?))
        }
        "US" if (1..=15).contains(&ticker.len())
            && ticker.as_bytes()[0].is_ascii_uppercase()
            && ticker
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') =>
        {
            Some(ticker.into())
        }
        _ => None,
    }
}

fn shell_word(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\"'\"'"))
}

fn command(config: &Config, ticker: &str, date: NaiveDate) -> Result<Command, String> {
    let get = |key| config.get_str(key).unwrap_or_default().trim();
    let project = get("stocks.research.project");
    let host = get("stocks.research.host");
    let python = get("stocks.research.python");
    if project.is_empty() {
        return Err("请在 stocks.research.project 填写 TradingAgents 项目目录".into());
    }
    let mut command = if host.is_empty() {
        let directory = Path::new(project);
        if !directory.join("tradingagents").is_dir() {
            return Err("该目录里找不到 tradingagents 项目".into());
        }
        let venv = directory.join(".venv/Scripts/python.exe");
        let mut command = if !python.is_empty() {
            Command::new(python)
        } else if venv.is_file() {
            Command::new(
                venv.canonicalize()
                    .map_err(|_| "无法打开 TradingAgents 的 Python")?,
            )
        } else {
            Command::new("python")
        };
        command
            .current_dir(directory)
            .args(["-", ticker, &date.to_string()]);
        command
    } else {
        let valid_component = |part: &str| {
            part.as_bytes()
                .first()
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        };
        let valid_host = host.split_once('@').map_or_else(
            || valid_component(host),
            |(user, machine)| valid_component(user) && valid_component(machine),
        );
        if !valid_host || !project.starts_with('/') {
            return Err("请检查 SSH 主机名和服务器上的项目绝对路径".into());
        }
        let args = format!("- {} {}", shell_word(ticker), shell_word(&date.to_string()));
        let invoke = if python.is_empty() {
            format!(
                "if [ -x .venv/bin/python ]; then exec .venv/bin/python {args}; fi; exec python3 {args}"
            )
        } else {
            format!("exec {} {args}", shell_word(python))
        };
        let remote = format!("cd {} && {invoke}", shell_word(project));
        let mut command = Command::new("ssh");
        command.args([
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=8",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ServerAliveInterval=30",
            host,
            &remote,
        ]);
        command
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.creation_flags(0x0800_0000).kill_on_drop(true);
    Ok(command)
}

pub async fn run(config: Config, code: &str, date: NaiveDate) -> Result<Vec<String>, String> {
    let ticker =
        symbol(code).ok_or("请输入沪深、港股或美股代码，例如 sh600519、hk00700、usAAPL")?;
    let mut child = command(&config, &ticker, date)?
        .spawn()
        .map_err(|_| "无法启动 TradingAgents")?;
    let mut stdin = child.stdin.take().ok_or("无法传入研究脚本")?;
    let output = tokio::time::timeout(Duration::from_secs(900), async move {
        stdin.write_all(SCRIPT).await?;
        drop(stdin);
        child.wait_with_output().await
    })
    .await
    .map_err(|_| "研究超过 15 分钟")?
    .map_err(|_| "研究进程提前结束")?;
    if !output.status.success() {
        return Err("TradingAgents 启动失败，请检查连接设置".into());
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let report: Value = serde_json::from_str(raw.trim_end().lines().last().unwrap_or_default())
        .map_err(|_| "研究报告格式无效")?;
    match report["error"].as_str() {
        Some("dependencies") => return Err("TradingAgents 依赖未装齐".into()),
        Some("analysis") => return Err("研究失败，请检查模型设置和数据源".into()),
        _ => {}
    }
    let actual = report["date"]
        .as_str()
        .and_then(|value| value.parse::<NaiveDate>().ok());
    let actual = actual
        .filter(|actual| (0..=1).contains(&(date - *actual).num_days()))
        .ok_or("研究报告日期无效")?;
    if report["symbol"] != ticker || !report["sections"].is_object() {
        return Err("研究报告返回了不同的标的或无效内容".into());
    }
    let mut lines = vec![format!("{ticker} · {actual}")];
    for (key, heading) in [
        ("summary", "综合研判"),
        ("market", "行情依据"),
        ("news", "新闻依据"),
        ("fundamentals", "基本面依据"),
        ("risk", "风险观点"),
    ] {
        if let Some(text) = report["sections"][key]
            .as_str()
            .filter(|text| !text.trim().is_empty())
        {
            lines.push(format!("{heading}\n{text}"));
        }
    }
    if lines.len() == 1 {
        Err("研究报告没有正文".into())
    } else {
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_provider_tickers_and_quotes_remote_arguments() {
        assert_eq!(symbol("hk00700").as_deref(), Some("0700.HK"));
        assert_eq!(symbol("SZ000001").as_deref(), Some("000001.SZ"));
        assert_eq!(symbol("usbrk-b").as_deref(), Some("BRK-B"));
        assert!(symbol("us;bad").is_none());
        assert_eq!(shell_word("/opt/a'b"), "'/opt/a'\"'\"'b'");
    }
}
