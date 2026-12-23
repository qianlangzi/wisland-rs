use crate::{
    fund_workflows,
    stocks::{StockService, normalize_stock_code},
};
use chrono::{DateTime, NaiveDate, TimeDelta, Timelike, Utc};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct DailyPrice {
    pub micros: u64,
    pub distribution: bool,
}

#[derive(Clone, Debug)]
pub struct History {
    pub name: String,
    pub days: BTreeMap<NaiveDate, DailyPrice>,
}

impl History {
    pub fn recent_points(&self) -> Option<Vec<f32>> {
        let mut points: Vec<_> = self
            .days
            .values()
            .rev()
            .take(30)
            .map(|p| p.micros as f32 / 1_000_000.0)
            .collect();
        points.reverse();
        (points.len() >= 2).then_some(points)
    }
}

fn price(v: &Value, distribution: bool) -> Option<DailyPrice> {
    let price = v.as_f64().or_else(|| v.as_str()?.parse().ok())? * 1e6;
    if !(1.0..=1e14).contains(&price) || (price - price.round()).abs() > 0.001 {
        return None;
    }
    Some(DailyPrice {
        micros: price.round() as u64,
        distribution,
    })
}

// Use only completed daily bars. A conservative US cutoff also covers daylight saving.
fn stock_history(payload: &Value, key: &str, now: DateTime<Utc>) -> Option<History> {
    if payload["code"].as_i64()? != 0 {
        return None;
    }
    let block = &payload["data"][key];
    let name = block["qt"][key][1].as_str().unwrap_or_default().to_owned();
    let mut days = BTreeMap::new();
    let cutoff = if key.starts_with("us") {
        21 * 60 + 15
    } else {
        8 * 60 + 15
    };
    for bar in block["day"].as_array()? {
        let date: NaiveDate = bar[0].as_str()?.parse().ok()?;
        if date > now.date_naive()
            || (date == now.date_naive() && now.hour() * 60 + now.minute() < cutoff)
        {
            continue;
        }
        let entry = price(
            &bar[2],
            bar.as_array()?.iter().skip(6).any(Value::is_object),
        )?;
        if days.insert(date, entry).is_some() {
            return None;
        }
    }
    Some(History { name, days })
}

// No private strategy parameters (amounts, dates, holdings) in either request.
pub async fn fetch(code: &str) -> Option<History> {
    if fund_workflows::valid_code(code) {
        let (name, rows) = fund_workflows::raw_history(code).await.ok()?;
        let today = (Utc::now() + TimeDelta::hours(8)).date_naive();
        let mut days = BTreeMap::new();
        for (date, row) in rows {
            if date > today {
                continue;
            }
            let event = row["unitMoney"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty());
            days.insert(date, price(&row["y"], event)?);
        }
        return Some(History { name, days });
    }
    let (mut key, market) = normalize_stock_code(code)?;
    if market == "us" {
        let quote = StockService::new()
            .ok()?
            .fetch_quotes(&[code])
            .await
            .ok()?
            .pop()?;
        if !quote.sym.contains('.') || normalize_stock_code(&format!("us{}", quote.sym))?.0 != key {
            return None;
        }
        key = format!("us{}", quote.sym);
    }
    let payload: Value = crate::shared_http_client()
        .get("https://web.ifzq.gtimg.cn/appstock/app/fqkline/get")
        .query(&[("param", format!("{key},day,,,640,"))])
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    stock_history(&payload, &key, Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "queries public sample instruments on both quote services"]
    async fn live_investment_history_samples() {
        let mut failures = Vec::new();
        for code in ["110022", "sh600000", "hk00700", "usAAPL"] {
            if !fetch(code)
                .await
                .is_some_and(|h| h.days.len() > 10 && !h.name.is_empty())
            {
                failures.push(code);
            }
        }
        assert!(failures.is_empty(), "failed samples: {failures:?}");
    }

    #[test]
    fn validates_identity_close_and_market_cutoff() {
        let mut data = serde_json::json!({"code":0,"data":{"usXYZ.OQ":{"day":[
            ["2026-12-21","22","23.454"],["2026-12-22","23","25"]]}}});
        let now = "2026-12-22T18:00:00Z".parse().unwrap();
        assert!(stock_history(&data, "usOTHER.OQ", now).is_none());
        let days = stock_history(&data, "usXYZ.OQ", now).unwrap().days;
        assert_eq!(days.len(), 1);
        assert_eq!(days.values().next().unwrap().micros, 23_454_000);
        data["data"]["usXYZ.OQ"]["day"][0][2] = 0.into();
        assert!(stock_history(&data, "usXYZ.OQ", now).is_none());
    }
}
