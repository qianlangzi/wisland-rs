use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use chrono::{DateTime, Datelike, NaiveDate};
use reqwest::Client;
use serde_json::Value;

pub fn valid_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())
}

fn client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .user_agent("Mozilla/5.0")
        .no_proxy()
        .timeout(Duration::from_secs(8))
        .build()
}

#[derive(Clone, Debug)]
pub struct PublishedNav {
    pub code: String,
    pub name: String,
    pub date: NaiveDate,
    pub nav: f64,
    pub change: Option<f64>,
    pub recent_navs: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FundSearchHit {
    pub code: String,
    pub name: String,
}

pub async fn search_funds(query: &str) -> Result<Vec<FundSearchHit>, String> {
    let key = query.trim();
    if key.is_empty() {
        return Err("请输入基金名称或六位代码".into());
    }
    let search: Value = async {
        client()?
            .get("https://fundsuggest.eastmoney.com/FundSearch/api/FundSearchAPI.ashx")
            .query(&[("m", "1"), ("key", key)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }
    .await
    .map_err(|_| "基金搜索失败，请稍后重试")?;
    let hits: Vec<FundSearchHit> = search["Datas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["FundBaseInfo"].is_object())
        .filter_map(|entry| {
            let code = entry["CODE"].as_str()?.trim();
            let name = entry["NAME"].as_str()?.trim();
            (valid_code(code) && !name.is_empty()).then(|| FundSearchHit {
                code: code.to_owned(),
                name: name.to_owned(),
            })
        })
        .collect();
    Ok(hits)
}

pub async fn resolve_and_fetch_nav(query: &str) -> Result<PublishedNav, String> {
    let trimmed = query.trim();
    if valid_code(trimmed) {
        return published_nav(trimmed).await;
    }
    let hits = search_funds(trimmed).await?;
    let Some(first) = hits.first() else {
        return Err(format!("未找到与“{trimmed}”匹配的场外基金"));
    };
    published_nav(&first.code).await
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|value| value.is_finite())
}

pub async fn published_nav(code: &str) -> Result<PublishedNav, String> {
    if !valid_code(code) {
        return Err("请输入六位基金代码".into());
    }
    let data = async {
        let client = client()?;
        let search: Value = client
            .get("https://fundsuggest.eastmoney.com/FundSearch/api/FundSearchAPI.ashx")
            .query(&[("m", "1"), ("key", code)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let name = search["Datas"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["CODE"] == code && entry["FundBaseInfo"].is_object())
            .and_then(|entry| entry["NAME"].as_str())
            .map(str::to_owned);
        let Some(name) = name else {
            return Ok(None);
        };
        let nav: Value = client
            .get("https://api.fund.eastmoney.com/f10/lsjz")
            .header("Referer", "https://fundf10.eastmoney.com/")
            .query(&[("fundCode", code), ("pageIndex", "1"), ("pageSize", "20")])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok::<_, reqwest::Error>(Some((name, nav)))
    }
    .await
    .map_err(|_| "基金净值获取失败，请稍后重试")?;
    let Some((name, nav)) = data else {
        return Err("未找到该基金".into());
    };
    let list = nav["Data"]["LSJZList"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let row = list.first().ok_or("该基金暂无可用的单位净值")?;
    let (nav_val, date) = number(&row["DWJZ"])
        .filter(|value| *value > 0.0)
        .zip(row["FSRQ"].as_str().and_then(|date| date.parse().ok()))
        .ok_or("该基金暂无可用的单位净值")?;
    let mut recent_navs: Vec<f32> = list
        .iter()
        .filter_map(|item| number(&item["DWJZ"]).map(|v| v as f32))
        .collect();
    recent_navs.reverse();
    Ok(PublishedNav {
        code: code.into(),
        name,
        date,
        nav: nav_val,
        change: number(&row["JZZZL"]),
        recent_navs,
    })
}

pub struct SimulationRequest {
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub budget_cents: u64,
    pub fee_percent: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Strategy {
    pub orders: usize,
    pub fees: f64,
    pub final_value: f64,
    pub drawdown: f64,
}

pub struct Simulation {
    pub first: NaiveDate,
    pub last: NaiveDate,
    pub weekly: Strategy,
    pub monthly: Strategy,
}

pub async fn simulate(code: &str, request: SimulationRequest) -> Result<Simulation, String> {
    if !valid_code(code)
        || request.start > request.end
        || request.budget_cents == 0
        || !(0.0..100.0).contains(&request.fee_percent)
    {
        return Err("请检查基金代码、日期、金额和费率".into());
    }
    let response = history_source(code).await?;
    let points = parse_nav_history(&response, code, &request)?;
    compare(&points, &request)
}

async fn history_source(code: &str) -> Result<String, String> {
    async {
        client()?
            .get(format!(
                "https://fund.eastmoney.com/pingzhongdata/{code}.js"
            ))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await
    }
    .await
    .map_err(|_| "历史净值获取失败，请稍后重试".into())
}

fn history_rows(source: &str, code: &str) -> Result<(String, BTreeMap<NaiveDate, Value>), String> {
    // Parse the JSON values assigned by the historical data response.
    let assignment = |key: &str| {
        let (_, tail) = source.split_once(key)?;
        let tail = tail.trim_start().strip_prefix('=')?.trim_start();
        serde_json::Deserializer::from_str(tail)
            .into_iter::<Value>()
            .next()?
            .ok()
    };
    if assignment("var fS_code").as_ref().and_then(Value::as_str) != Some(code) {
        return Err("历史净值返回了其他基金代码".into());
    }
    let data = assignment("var Data_netWorthTrend").ok_or("基金暂无历史净值")?;
    let mut rows = BTreeMap::new();
    let Value::Array(data) = data else {
        return Err("历史净值格式无效".into());
    };
    for row in data {
        let stamp = row["x"].as_i64().ok_or("历史净值日期无效")?;
        let date = DateTime::from_timestamp_millis(stamp.saturating_add(8 * 3_600_000))
            .ok_or("历史净值日期无效")?
            .date_naive();
        if rows.insert(date, row).is_some() {
            return Err("历史净值日期重复".into());
        }
    }
    let name = assignment("var fS_name")
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    Ok((name, rows))
}

pub(crate) async fn raw_history(
    code: &str,
) -> Result<(String, BTreeMap<NaiveDate, Value>), String> {
    if !valid_code(code) {
        return Err("基金代码无效".into());
    }
    history_rows(&history_source(code).await?, code)
}

fn parse_nav_history(
    source: &str,
    code: &str,
    request: &SimulationRequest,
) -> Result<Vec<(NaiveDate, f64)>, String> {
    let (_, rows) = history_rows(source, code)?;
    let mut scale = 1.0;
    let mut previous: Option<f64> = None;
    let mut points = Vec::new();
    for (date, row) in rows
        .into_iter()
        .filter(|(d, _)| (request.start..=request.end).contains(d))
    {
        let nav = number(&row["y"])
            .filter(|value| *value > 0.0)
            .ok_or("区间内存在无效净值")?;
        if let Some(previous) = previous
            && row["unitMoney"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        {
            let growth = number(&row["equityReturn"])
                .filter(|value| *value > -100.0)
                .ok_or("区间内有无法复权的分红或份额折算")?;
            scale *= (previous / nav) * (1.0 + growth / 100.0);
        }
        let adjusted = nav * scale;
        if !(adjusted > 0.0 && adjusted.is_finite()) {
            return Err("区间内存在无效复权净值".into());
        }
        points.push((date, adjusted));
        previous = Some(nav);
    }
    Ok(points)
}

fn compare(points: &[(NaiveDate, f64)], request: &SimulationRequest) -> Result<Simulation, String> {
    let (first, _) = *points.first().ok_or("区间内暂无历史净值")?;
    let (last, _) = *points.last().unwrap();
    let strategy = |group: fn(NaiveDate) -> (i32, u32)| {
        let mut periods = BTreeSet::new();
        let buy_days: BTreeSet<_> = points
            .iter()
            .filter_map(|(date, _)| periods.insert(group(*date)).then_some(*date))
            .collect();
        let order_cents = request.budget_cents / buy_days.len() as u64;
        let extra = request.budget_cents % buy_days.len() as u64;
        let mut cash = request.budget_cents;
        let mut shares = 0.0;
        let mut fees = 0.0;
        let mut peak = cash as f64 / 100.0;
        let mut orders = 0;
        let mut final_value = peak;
        let mut drawdown: f64 = 0.0;
        for &(date, nav) in points {
            if buy_days.contains(&date) {
                let cents = order_cents + u64::from((orders as u64) < extra);
                if cents > 0 {
                    let fee = (cents as f64 * request.fee_percent / (100.0 + request.fee_percent))
                        .round();
                    cash -= cents;
                    shares += (cents as f64 - fee) / 100.0 / nav;
                    fees += fee / 100.0;
                    orders += 1;
                }
            }
            final_value = cash as f64 / 100.0 + shares * nav;
            peak = peak.max(final_value);
            drawdown = drawdown.max((peak - final_value) / peak * 100.0);
        }
        Strategy {
            orders,
            fees,
            final_value,
            drawdown,
        }
    };
    Ok(Simulation {
        first,
        last,
        weekly: strategy(|date| (date.iso_week().year(), date.iso_week().week())),
        monthly: strategy(|date| (date.year(), date.month())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulation_allocates_whole_cents_and_counts_the_drawdown_on_total_assets() {
        let start = "2026-01-05".parse().unwrap();
        let middle = "2026-01-12".parse().unwrap();
        let end = "2026-02-02".parse().unwrap();
        let result = compare(
            &[(start, 2.0), (middle, 1.0), (end, 2.0)],
            &SimulationRequest {
                start,
                end,
                budget_cents: 30_001,
                fee_percent: 0.0,
            },
        )
        .unwrap();
        assert_eq!(result.weekly.orders, 3);
        assert_eq!(result.monthly.orders, 2);
        assert!((result.weekly.final_value - 400.01).abs() < 0.001);
        assert!((result.monthly.final_value - 300.01).abs() < 0.001);
        assert!(result.monthly.drawdown > result.weekly.drawdown);
    }
}
