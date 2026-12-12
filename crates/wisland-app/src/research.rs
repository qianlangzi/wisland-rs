use chrono::NaiveDate;
use std::time::Duration;
use wisland_core::config::Config;
use wisland_services::stocks::{StockQuote, StockService};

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

// The built-in view uses only observed quotes. Multi-agent ratings require the research API.
fn market_report(
    ticker: &str,
    date: NaiveDate,
    quote: &StockQuote,
    minutes: &[f32],
) -> Result<ResearchReportView, String> {
    if symbol(&quote.code).as_deref() != Some(ticker)
        || !(quote.price.is_finite() && quote.price > 0.0)
    {
        return Err("未取得匹配标的的有效报价".into());
    }
    let mut points = vec![format!("{} · 最新价 {:.3}", quote.name, quote.price)];
    if quote.prev_close > 0.0 && quote.prev_close.is_finite() {
        let change = quote.price - quote.prev_close;
        points.push(format!(
            "昨收 {:.3} · 涨跌 {:+.3}（{:+.2}%）",
            quote.prev_close,
            change,
            change / quote.prev_close * 100.0
        ));
    }
    let mut sections = vec![("行情依据".into(), points.join("\n"))];
    let samples: Vec<_> = minutes
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(f64::from)
        .collect();
    if samples.len() >= 2 {
        let (mut peak, mut low, mut drawdown) = (samples[0], samples[0], 0.0_f64);
        for price in &samples {
            peak = peak.max(*price);
            low = low.min(*price);
            drawdown = drawdown.max((peak - price) / peak);
        }
        sections.push((
            "分时走势".into(),
            format!(
                "有效样本 {} 个\n样本区间 {low:.3} 至 {peak:.3}\n样本内最大回撤 {:.2}%",
                samples.len(),
                drawdown * 100.0
            ),
        ));
    }
    let risk = "数据来自腾讯行情，可能延迟。日期为查询日期。未分析新闻和财报，不生成投资评级。";
    sections.push(("数据范围".into(), risk.into()));
    let body = sections
        .iter()
        .map(|(name, body)| format!("{name}\n{body}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(ResearchReportView {
        symbol: ticker.into(),
        date: date.to_string(),
        rating: "MARKET".into(),
        rating_cn: "行情".into(),
        summary_points: points,
        risk_note: risk.into(),
        sections,
        full_text: format!("{ticker} · {date}\n\n{body}"),
        cached: false,
    })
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
    let ticker = symbol(code).ok_or("请输入股票代码，例如 sh600519、hk00700、usAAPL")?;
    if base.is_empty() {
        on_progress("读取最新行情".into(), 10);
        let service = StockService::new().map_err(|_| "行情客户端初始化失败")?;
        let quote = service
            .fetch_quotes(&[code])
            .await
            .map_err(|_| "无法连接行情服务")?
            .into_iter()
            .next()
            .ok_or("未获得该标的的行情数据")?;
        on_progress("计算分时走势".into(), 65);
        let minutes = service
            .fetch_minute(code, Some(&quote.sym))
            .await
            .unwrap_or_default();
        return market_report(&ticker, date, &quote, &minutes);
    }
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
    fn maps_provider_tickers() {
        assert_eq!(symbol("hk00700").as_deref(), Some("0700.HK"));
        assert_eq!(symbol("SZ000001").as_deref(), Some("000001.SZ"));
        assert_eq!(symbol("usbrk-b").as_deref(), Some("BRK-B"));
        assert!(symbol("us;bad").is_none());
    }

    #[test]
    fn native_report_uses_matching_quotes_and_real_samples() {
        let quote = StockQuote {
            code: "usAAPL".into(),
            market: "us".into(),
            name: "Apple".into(),
            sym: "AAPL".into(),
            price: 105.0,
            prev_close: 100.0,
            change: 5.0,
            pct: 5.0,
        };
        let date = "2026-12-12".parse().unwrap();
        let view = market_report(
            "AAPL",
            date,
            &quote,
            &[100.0, 120.0, f32::NAN, 0.0, 90.0, 105.0],
        )
        .unwrap();
        assert!(view.full_text.contains("25.00%"));
        assert!(view.full_text.contains("+5.00%"));
        assert_eq!(view.rating, "MARKET");
        assert_eq!(
            market_report("AAPL", date, &quote, &[])
                .unwrap()
                .sections
                .len(),
            2
        );
        assert!(market_report("QQQ", date, &quote, &[]).is_err());
    }
}
