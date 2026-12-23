use std::{collections::BTreeMap, fs, path::Path};

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, TimeDelta, Timelike, Utc, Weekday};
use serde_json::{Map, Value, json};
use wisland_core::config::{Config, write_json_atomic};
use wisland_services::stocks::{StockAlert, StockQuote};

pub(crate) fn enabled(config: &Config, watchlist: &[String]) -> bool {
    config
        .get_f64("stocks.pct_alert")
        .is_some_and(|v| v.is_finite() && v > 0.)
        || config
            .get("stocks.alerts")
            .and_then(Value::as_object)
            .is_some_and(|rules| {
                watchlist.iter().any(|item| {
                    wisland_services::stocks::normalize_stock_code(item).is_some_and(|(code, _)| {
                        rules.keys().any(|rule| rule.eq_ignore_ascii_case(&code))
                    })
                })
            })
}

#[derive(Default)]
pub struct AlertHistory {
    days: BTreeMap<String, BTreeMap<String, Map<String, Value>>>,
    dirty: bool,
}

impl AlertHistory {
    pub fn read(path: &Path) -> Result<Self, String> {
        match fs::read(path) {
            Ok(bytes) => Ok(Self {
                days: serde_json::from_slice(&bytes).map_err(|_| "无法解析股票提醒历史")?,
                dirty: false,
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err("无法读取股票提醒历史".into()),
        }
    }

    pub fn evaluate(
        &mut self,
        quotes: &[StockQuote],
        config: &Config,
        time: DateTime<Utc>,
    ) -> Vec<StockAlert> {
        let mut output = Vec::new();
        let threshold = config.get_f64("stocks.pct_alert").unwrap_or(0.0);
        let rules = config.get("stocks.alerts").and_then(Value::as_object);
        for quote in quotes {
            let Some(date) = active_day(&quote.market, time) else {
                continue;
            };
            if quote.price <= 0.0 || !quote.price.is_finite() || !quote.pct.is_finite() {
                continue;
            }
            let seen = self
                .days
                .entry(date.to_string())
                .or_default()
                .entry(quote.code.clone())
                .or_default();
            let mut emit = |text| {
                self.dirty = true;
                output.push(StockAlert {
                    code: quote.code.clone(),
                    name: quote.name.clone(),
                    pct: quote.pct,
                    text,
                });
            };
            if threshold.is_finite() && threshold > 0.0 && quote.pct.abs() >= threshold {
                let direction = if quote.pct > 0.0 { "up" } else { "down" };
                let level = (quote.pct.abs() / threshold + 1e-9).floor() as u64;
                if level > seen.get(direction).and_then(Value::as_u64).unwrap_or(0) {
                    seen.insert(direction.into(), json!(level));
                    emit(format!("{:+.2}%", quote.pct));
                }
            }
            if let Some((_, rule)) = rules.and_then(|rules| {
                rules
                    .iter()
                    .find(|(code, _)| code.eq_ignore_ascii_case(&quote.code))
            }) {
                for (key, label) in [("above", "突破"), ("below", "跌破")] {
                    let price = rule[key]
                        .as_f64()
                        .or_else(|| rule[key].as_str()?.parse().ok());
                    if let Some(price) = price.filter(|value| value.is_finite() && *value > 0.0)
                        && seen.get(key).and_then(Value::as_bool) != Some(true)
                        && if key == "above" {
                            quote.price >= price
                        } else {
                            quote.price <= price
                        }
                    {
                        seen.insert(key.into(), json!(true));
                        emit(format!("{label} {price}（现价 {:.2}）", quote.price));
                    }
                }
            }
        }
        output
    }

    pub fn persist(&mut self, path: &Path) -> Result<(), String> {
        if self.dirty {
            while self.days.len() > 5 {
                self.days.pop_first();
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            write_json_atomic(path, &self.days).map_err(|error| error.to_string())?;
            self.dirty = false;
        }
        Ok(())
    }
}

pub fn market_status(market: &str, now: DateTime<Utc>) -> &'static str {
    let cn = now.with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap());
    let day = cn.date_naive();
    let weekday = cn.weekday().num_days_from_monday();
    let hm = cn.hour() * 100 + cn.minute();
    if market == "hk" {
        if weekday >= 5 {
            return "休市";
        }
        if (930..1200).contains(&hm) || (1300..1600).contains(&hm) {
            return "交易中";
        }
        if (1200..1300).contains(&hm) {
            return "午间休市";
        }
        return "已收盘";
    }
    if market == "us" {
        let year = cn.year();
        let is_dst = NaiveDate::from_weekday_of_month_opt(year, 3, Weekday::Sun, 2)
            .zip(NaiveDate::from_weekday_of_month_opt(
                year,
                11,
                Weekday::Sun,
                1,
            ))
            .is_some_and(|(spring, fall)| spring < day && day <= fall);
        let (open, close) = if is_dst { (2130, 400) } else { (2230, 500) };
        if hm >= open {
            return if weekday < 5 { "交易中" } else { "休市" };
        }
        if hm < close {
            return if (1..=5).contains(&weekday) {
                "交易中"
            } else {
                "休市"
            };
        }
        return "已收盘";
    }
    if weekday >= 5 {
        return "休市";
    }
    if (915..930).contains(&hm) {
        return "集合竞价";
    }
    if (930..1130).contains(&hm) || (1300..1500).contains(&hm) {
        return "交易中";
    }
    if (1130..1300).contains(&hm) {
        return "午间休市";
    }
    "已收盘"
}

pub fn active_day(market: &str, now: DateTime<Utc>) -> Option<NaiveDate> {
    let cn = now.with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap());
    let day = cn.date_naive();
    let weekday = cn.weekday().num_days_from_monday();
    let minute = cn.hour() * 60 + cn.minute();
    if market == "us" {
        let year = cn.year();
        let spring = NaiveDate::from_weekday_of_month_opt(year, 3, Weekday::Sun, 2)?;
        let fall = NaiveDate::from_weekday_of_month_opt(year, 11, Weekday::Sun, 1)?;
        let (open, close) = if (spring < day) && (day <= fall) {
            (1290, 240)
        } else {
            (1350, 300)
        };
        return ((minute >= open && weekday < 5) || (minute < close && (1..=5).contains(&weekday)))
            .then(|| (cn - TimeDelta::hours(8)).date_naive());
    }
    let (morning_close, afternoon_close) = if market == "hk" {
        (720, 960)
    } else {
        (690, 900)
    };
    (weekday < 5
        && ((570..morning_close).contains(&minute) || (780..afternoon_close).contains(&minute)))
    .then_some(day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_watch_requires_percentage_or_matching_price_alert() {
        let mut cfg = Config::default();
        let watchlist = ["usAAPL".to_string()];
        cfg.set("stocks.pct_alert", json!(3));
        assert!(enabled(&cfg, &watchlist));
        cfg.set("stocks.pct_alert", json!(0));
        cfg.set("stocks.alerts", json!({"usNVDA": {"above": 50}}));
        assert!(!enabled(&cfg, &watchlist));
        cfg.set("stocks.alerts", json!({"usaapl": {"below": "100"}}));
        assert!(enabled(&cfg, &watchlist));
        assert!(enabled(&cfg, &[" usAAPL.OQ ".to_string()]));
    }

    #[test]
    fn us_alerts_keep_fridays_trade_date_after_china_midnight() {
        let evening = "2026-12-11T15:00:00Z".parse().unwrap();
        let morning = "2026-12-11T18:00:00Z".parse().unwrap();
        let closed = "2026-12-11T22:00:00Z".parse().unwrap();
        assert_eq!(active_day("us", evening), active_day("us", morning));
        assert_eq!(active_day("us", morning).unwrap().to_string(), "2026-12-11");
        assert!(active_day("us", closed).is_none());
    }
}
