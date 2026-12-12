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
    for (key, heading) in SECTIONS {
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

const SECTIONS: [(&str, &str); 5] = [
    ("summary", "综合研判"),
    ("market", "行情依据"),
    ("news", "新闻依据"),
    ("fundamentals", "基本面依据"),
    ("risk", "风险观点"),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResearchReportView {
    pub symbol: String,
    pub date: String,
    pub rating: String,
    pub rating_cn: String,
    pub summary_points: Vec<String>,
    pub risk_note: String,
    pub sections: Vec<(String, String)>,
    pub full_text: String,
    pub cached: bool,
}

#[derive(serde::Deserialize)]
struct Job {
    job_id: String,
    symbol: String,
    date: String,
    status: String,
    stage: String,
    progress: u8,
    cached: bool,
    error: Option<String>,
    report: Option<Report>,
}

#[derive(serde::Deserialize)]
struct Report {
    rating: String,
    summary_points: Vec<String>,
    risk_note: String,
    sections: std::collections::HashMap<String, String>,
    plain_text: String,
}

fn rating(value: &str) -> (&'static str, &'static str) {
    match value.trim().to_ascii_lowercase().as_str() {
        "buy" | "买入" => ("Buy", "买入"),
        "overweight" | "增持" => ("Overweight", "增持"),
        "hold" | "持有" => ("Hold", "持有"),
        "underweight" | "减持" => ("Underweight", "减持"),
        "sell" | "卖出" => ("Sell", "卖出"),
        _ => ("REVIEW", "待复核"),
    }
}

fn parse_report(job: Job) -> Result<ResearchReportView, String> {
    let mut report = job.report.ok_or("研究报告缺失")?;
    let (rating, rating_cn) = rating(&report.rating);
    let sections: Vec<_> = SECTIONS
        .into_iter()
        .filter_map(|(key, title)| {
            let text = report.sections.remove(key)?;
            (!text.trim().is_empty()).then(|| (title.to_owned(), text))
        })
        .collect();
    if report.plain_text.trim().is_empty() || sections.is_empty() {
        return Err("研究报告没有正文".into());
    }
    Ok(ResearchReportView {
        symbol: job.symbol,
        date: job.date,
        rating: rating.into(),
        rating_cn: rating_cn.into(),
        summary_points: report
            .summary_points
            .into_iter()
            .filter(|point| !point.trim().is_empty())
            .take(3)
            .collect(),
        risk_note: report.risk_note,
        sections,
        full_text: report.plain_text,
        cached: job.cached,
    })
}

fn jobs_url(base: &str) -> Result<String, String> {
    let invalid = "研究 API 地址无效";
    let url = reqwest::Url::parse(base.trim()).map_err(|_| invalid)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid.into());
    }
    Ok(format!(
        "{}/api/research/jobs",
        url.as_str().trim_end_matches('/')
    ))
}

fn authorize(request: reqwest::RequestBuilder, token: &str) -> reqwest::RequestBuilder {
    if token.trim().is_empty() {
        request
    } else {
        request.bearer_auth(token.trim())
    }
}

pub async fn run_with_progress(
    config: Config,
    code: &str,
    date: NaiveDate,
    on_progress: impl Fn(String, u8) + Send + Sync,
) -> Result<ResearchReportView, String> {
    let base = config
        .get_str("stocks.research.api_url")
        .unwrap_or_default()
        .trim();
    if base.is_empty() {
        on_progress("正在运行 TradingAgents".into(), 10);
        let lines = run(config, code, date).await?;
        let (symbol, day) = lines[0].split_once(" · ").ok_or("研究报告格式无效")?;
        let sections: Vec<_> = lines
            .iter()
            .skip(1)
            .filter_map(|line| line.split_once('\n'))
            .map(|(title, body)| (title.to_owned(), body.to_owned()))
            .collect();
        let summary = sections
            .iter()
            .find(|(title, _)| title == "综合研判")
            .map(|(_, body)| body.as_str())
            .unwrap_or_default();
        let (rating, rating_cn) = summary
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once([':', '：'])?;
                matches!(
                    key.trim_matches([' ', '*', '#']),
                    "评级" | "最终评级" | "Rating" | "Final Rating"
                )
                .then(|| rating(value.trim_matches([' ', '*'])))
            })
            .unwrap_or_else(|| rating("REVIEW"));
        return Ok(ResearchReportView {
            symbol: symbol.into(),
            date: day.into(),
            rating: rating.into(),
            rating_cn: rating_cn.into(),
            summary_points: summary
                .lines()
                .filter(|line| !line.trim().is_empty())
                .take(3)
                .map(|line| line.chars().take(90).collect())
                .collect(),
            risk_note: sections
                .iter()
                .find(|(title, _)| title == "风险观点")
                .map(|(_, text)| text.chars().take(90).collect())
                .unwrap_or_default(),
            sections,
            full_text: lines.join("\n\n"),
            cached: false,
        });
    }
    let ticker = symbol(code).ok_or("股票代码无效")?;
    let jobs = jobs_url(base)?;
    let token = config
        .get_str("stocks.research.api_token")
        .unwrap_or_default();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法初始化研究客户端")?;
    tokio::time::timeout(Duration::from_secs(900), async {
        let mut request = client
            .post(&jobs)
            .json(&serde_json::json!({"symbol":ticker,"date":date.to_string(),"force":false}));
        let mut id = None;
        loop {
            let response = authorize(request, token)
                .send()
                .await
                .map_err(|_| "无法连接研究服务器")?;
            match response.status().as_u16() {
                200 | 202 => (),
                401 => return Err("研究 API 令牌无效".into()),
                status => return Err(format!("研究服务器错误 HTTP {status}")),
            }
            let job: Job = response.json().await.map_err(|_| "研究任务格式无效")?;
            if job.symbol != ticker
                || !job
                    .date
                    .parse::<NaiveDate>()
                    .is_ok_and(|day| (0..=1).contains(&(date - day).num_days()))
                || job.job_id.is_empty()
                || !job
                    .job_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                || id.as_ref().is_some_and(|expected| expected != &job.job_id)
            {
                return Err("研究任务信息不匹配".into());
            }
            on_progress(job.stage.clone(), job.progress.min(100));
            match job.status.as_str() {
                "done" => return parse_report(job),
                "queued" | "running" => (),
                _ => return Err(job.error.unwrap_or_else(|| "研究失败".into())),
            }
            request = client.get(format!("{jobs}/{}", job.job_id));
            id = Some(job.job_id);
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    })
    .await
    .map_err(|_| "研究超过 15 分钟")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cached_report_in_display_order() {
        let job: Job = serde_json::from_value(serde_json::json!({
            "job_id":"abc", "symbol":"QQQ", "date":"2026-12-12", "status":"done", "progress":100, "cached":true,"stage":"已完成",
            "report":{"rating":"Overweight","rating_cn":"增持","summary_points":["","观察"],"risk_note":"波动","sections":{"risk":"波动","summary":"观察","market":""},"plain_text":"全文"}
        })).unwrap();
        let view = parse_report(job).unwrap();
        assert!(view.cached);
        assert_eq!(view.summary_points, ["观察"]);
        assert_eq!(view.sections[0].0, "综合研判");
        assert_eq!(view.sections.len(), 2);
        assert_eq!(view.rating_cn, "增持");
        assert_eq!(view.full_text, "全文");
    }

    #[test]
    fn ratings_are_explicit() {
        assert_eq!(rating("SELL"), ("Sell", "卖出"));
        assert_eq!(rating("减持"), ("Underweight", "减持"));
        assert_eq!(rating("not Buy"), ("REVIEW", "待复核"));
    }

    #[test]
    fn normalizes_base_and_applies_optional_auth() {
        let jobs = jobs_url(" https://example.org/prefix/// ").unwrap();
        assert_eq!(jobs, "https://example.org/prefix/api/research/jobs");
        assert!(jobs_url("file:///tmp").is_err());
        assert!(jobs_url("https://host/?token=x").is_err());
        let client = reqwest::Client::new();
        let post = authorize(client.post(&jobs), " secret ").build().unwrap();
        assert_eq!(post.headers()["authorization"], "Bearer secret");
        let get = authorize(client.get(&jobs), " ").build().unwrap();
        assert!(!get.headers().contains_key("authorization"));
    }

    #[test]
    fn maps_provider_tickers_and_quotes_remote_arguments() {
        assert_eq!(symbol("hk00700").as_deref(), Some("0700.HK"));
        assert_eq!(symbol("SZ000001").as_deref(), Some("000001.SZ"));
        assert_eq!(symbol("usbrk-b").as_deref(), Some("BRK-B"));
        assert!(symbol("us;bad").is_none());
        assert_eq!(shell_word("/opt/a'b"), "'/opt/a'\"'\"'b'");
    }
}
