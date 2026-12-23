use crate::funds::decimal_units;
use chrono::{Datelike, Days, Months, NaiveDate};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};
use wisland_core::config::write_json_atomic;
use wisland_services::{
    fund_workflows::valid_code, investment_prices::History, stocks::normalize_stock_code,
};
use wisland_win32::private_data;

pub const PATH: &str = "data/investment_plans.json";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Cycle {
    Once,
    Sell,
    Daily,
    Weekly,
    Monthly,
    Confirmed,
}
impl Cycle {
    pub const ALL: [Self; 6] = [
        Self::Confirmed,
        Self::Once,
        Self::Sell,
        Self::Weekly,
        Self::Monthly,
        Self::Daily,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Confirmed => "快捷导入持仓",
            Self::Once => "单次买入",
            Self::Sell => "单次卖出",
            Self::Weekly => "每周定投",
            Self::Monthly => "每月定投",
            Self::Daily => "每日定投",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Confirmed => "持仓",
            Self::Once => "买入",
            Self::Sell => "卖出",
            Self::Weekly => "周定投",
            Self::Monthly => "月定投",
            Self::Daily => "日定投",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub code: String,
    pub cycle: Cycle,
    pub start: NaiveDate,
    pub cents: u64,
    pub fee_ppm: u64,
    pub units: Option<u64>,
    pub end: Option<NaiveDate>,
}

pub fn symbol(raw: &str) -> Option<String> {
    let code = raw.trim();
    if valid_code(code) {
        return Some(code.to_owned());
    }
    let (norm, market) = normalize_stock_code(code)?;
    match market {
        "a" if norm.len() == 8 => Some(norm),
        "hk" if norm.len() == 7 => Some(norm),
        "us" if norm.len() <= 17
            && norm.as_bytes()[2].is_ascii_alphabetic()
            && norm.eq_ignore_ascii_case(code) =>
        {
            Some(norm)
        }
        _ => None,
    }
}

pub fn decimal(value: u64, precision: u32) -> String {
    let factor = 10u64.pow(precision);
    let n = precision as usize;
    format!("{}.{:0n$}", value / factor, value % factor)
}
pub fn money(cents: i128) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let n = cents.unsigned_abs();
    format!("{sign}{}.{:02}", n / 100, n % 100)
}

impl Plan {
    pub fn currency_symbol(&self) -> &'static str {
        if self.code.starts_with("us") {
            "$"
        } else if self.code.starts_with("hk") {
            "HK$"
        } else {
            "¥"
        }
    }

    pub fn valid(&self) -> bool {
        symbol(&self.code).as_ref() == Some(&self.code)
            && (1990..=2199).contains(&self.start.year())
            && (1..100_000_000_000_000).contains(&self.cents)
            && self.fee_ppm < 1_000_000
            && match self.cycle {
                Cycle::Confirmed => {
                    self.units
                        .is_none_or(|v| v > 0 && v < 1_000_000_000_000_000_000)
                        && self.fee_ppm == 0
                        && self.end.is_none()
                }
                Cycle::Sell => {
                    self.units
                        .is_none_or(|v| v > 0 && v < 1_000_000_000_000_000_000)
                        && self.end.is_none()
                }
                _ => {
                    self.units.is_none()
                        && self.end.is_none_or(|end| {
                            self.cycle != Cycle::Once && end >= self.start && end.year() <= 2199
                        })
                }
            }
    }

    pub fn from_fields(
        code: String,
        cycle: Cycle,
        amount: &str,
        start: &str,
        extra: &str,
        end: &str,
    ) -> Option<Self> {
        let confirmed = cycle == Cycle::Confirmed;
        let extra_trimmed = extra.trim();
        let plan = Self {
            code,
            cycle,
            start: start.trim().parse().ok()?,
            cents: decimal_units(amount.trim(), 2)?,
            fee_ppm: if confirmed || extra_trimmed.is_empty() {
                0
            } else {
                decimal_units(extra_trimmed, 4)?
            },
            units: if confirmed {
                if extra_trimmed.is_empty() {
                    None
                } else {
                    Some(decimal_units(extra_trimmed, 6)?)
                }
            } else {
                None
            },
            end: if end.trim().is_empty() {
                None
            } else {
                Some(end.trim().parse().ok()?)
            },
        };
        plan.valid().then_some(plan)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Estimate {
    pub count: u64,
    pub paid: i128,
    pub units: i128,
    pub value: i128,
    pub today_diff: i128,
    pub previous_value: i128,
}

fn round(n: i128, d: i128) -> i128 {
    if n >= 0 {
        (n + d / 2) / d
    } else {
        -((-n + d / 2) / d)
    }
}

// Rebuild from an immutable schedule each time. No inferred order enters the user's ledger.
pub fn calculate(plan: &Plan, history: &History) -> Result<Estimate, &'static str> {
    calculate_with_orders(plan, history, |_, _| {})
}

// Track orders by execution date, regardless of the order of rows in the editor.
pub fn holding(
    plans: &[Plan],
    indices: &[usize],
    history: &History,
) -> Result<(Estimate, bool), &'static str> {
    let (&last, _) = history.days.last_key_value().ok_or("暂无报价")?;
    let mut pending = false;
    let mut total = Estimate::default();
    let mut orders = BTreeMap::new();
    let has_sales = indices.iter().any(|&i| plans[i].cycle == Cycle::Sell);
    for &i in indices {
        let plan = &plans[i];
        if plan.start > last {
            pending = true;
            continue;
        }
        let e = calculate_with_orders(plan, history, |day, units| {
            if has_sales {
                *orders.entry(day).or_insert(0i128) += units;
            }
        })?;
        total.paid += e.paid;
        total.units += e.units;
        total.value += e.value;
        total.today_diff += e.today_diff;
        total.previous_value += e.previous_value;
        total.count += e.count;
    }
    let mut balance = 0;
    for delta in orders.values() {
        balance += delta;
        if balance < 0 {
            return Err("卖出超出持仓");
        }
    }
    Ok((total, pending))
}

fn calculate_with_orders(
    plan: &Plan,
    history: &History,
    mut record: impl FnMut(NaiveDate, i128),
) -> Result<Estimate, &'static str> {
    let (&last, close) = history.days.last_key_value().ok_or("暂无报价")?;
    if plan.start > last {
        return Err("等待首个报价日");
    }
    if plan.units.is_none() && history.days.first_key_value().unwrap().0 > &plan.start {
        return Err("历史不足，请核对起始日");
    }
    let mut result = Estimate::default();
    let mut previous_units = 0;
    let mut order = |day, units| {
        record(day, units);
        if day < last {
            previous_units += units;
        }
    };
    let step = if valid_code(&plan.code) { 10_000 } else { 1 };
    let units_for =
        |cents, micros: u64| round(cents * 10_000_000_000, i128::from(micros) * step) * step;
    if plan.cycle == Cycle::Confirmed {
        result.paid = i128::from(plan.cents);
        let day = if let Some(units) = plan.units {
            result.units = i128::from(units);
            plan.start
        } else {
            let (&day, p) = history
                .days
                .range(plan.start..)
                .next()
                .ok_or("区间内无报价")?;
            result.units = units_for(result.paid, p.micros);
            if result.units == 0 {
                return Err("持仓金额过小");
            }
            day
        };
        if history
            .days
            .range(day..)
            .any(|(&d, p)| d > day && p.distribution)
        {
            return Err("有分红或折算，请核对份额");
        }
        order(day, result.units);
        result.count = 1;
    } else if plan.cycle == Cycle::Sell {
        let Some((&day, p)) = history.days.range(plan.start..).next() else {
            return Err("区间内无报价");
        };
        let gross = i128::from(plan.cents);
        let rate = i128::from(plan.fee_ppm);
        let sold_units = if let Some(u) = plan.units {
            i128::from(u)
        } else {
            units_for(gross, p.micros)
        };
        if sold_units == 0 {
            return Err("卖出金额过小");
        }
        let net_proceeds = gross - round(gross * rate, 1_000_000);
        result.units = -sold_units;
        order(day, result.units);
        result.paid = -net_proceeds;
        result.count = 1;
    } else {
        let gross = i128::from(plan.cents);
        let rate = i128::from(plan.fee_ppm);
        let net = gross - round(gross * rate, 1_000_000 + rate);
        let mut due = plan.start;
        let mut first = None;
        for (&date, p) in history.days.range(plan.start..) {
            if plan.end.is_some_and(|end| date > end) {
                break;
            }
            if date < due {
                continue;
            }
            // Equal cash budgets, fractional shares. Round per order, never per refresh.
            let units = units_for(net, p.micros);
            if units == 0 {
                return Err("每期金额过小");
            }
            order(date, units);
            result.units += units;
            result.count += 1;
            result.paid += gross;
            first.get_or_insert(date);
            match plan.cycle {
                Cycle::Once => break,
                Cycle::Daily => continue,
                Cycle::Weekly | Cycle::Monthly => {
                    // Merge missed slots over a closure into one purchase on reopening.
                    while due <= date {
                        due = if plan.cycle == Cycle::Weekly {
                            due.checked_add_days(Days::new(7))
                        } else {
                            let months = (due.year() - plan.start.year()) * 12 + due.month() as i32
                                - plan.start.month() as i32
                                + 1;
                            plan.start.checked_add_months(Months::new(months as u32))
                        }
                        .ok_or("日期范围无效")?;
                    }
                }
                Cycle::Confirmed | Cycle::Sell => unreachable!(),
            }
        }
        let Some(first) = first else {
            return Err("区间内无报价");
        };
        if history
            .days
            .range(first..)
            .any(|(&d, p)| d > first && p.distribution)
        {
            return Err("有分红或折算，请核对份额");
        }
    }
    result.value = round(
        result
            .units
            .checked_mul(i128::from(close.micros))
            .ok_or("数值过大")?,
        10_000_000_000,
    );
    if let Some((_, prev)) = history.days.iter().rev().nth(1) {
        result.previous_value = round(
            previous_units
                .checked_mul(i128::from(prev.micros))
                .ok_or("数值过大")?,
            10_000_000_000,
        );
        let delta = i128::from(close.micros) - i128::from(prev.micros);
        result.today_diff = round(
            previous_units.checked_mul(delta).ok_or("数值过大")?,
            10_000_000_000,
        );
    }
    Ok(result)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Encrypted {
    dpapi_v1: Vec<u8>,
}

pub fn save_private(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let mut plain = serde_json::to_vec(value).map_err(|_| "无法编码本地记录")?;
    let protected = private_data::protect(&mut plain);
    plain.fill(0);
    let data = Encrypted {
        dpapi_v1: protected.ok_or("Windows 加密失败，未保存")?,
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "无法创建本地目录")?;
    }
    write_json_atomic(path, &data).map_err(|_| "写入失败，原记录已保留".to_owned())
}

pub fn decode_private<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let mut data: Encrypted = serde_json::from_slice(bytes).ok()?;
    let mut plain = private_data::unprotect(&mut data.dpapi_v1)?;
    let result = serde_json::from_slice(&plain).ok();
    plain.fill(0);
    result
}

pub fn load(path: &Path) -> Result<Vec<Plan>, String> {
    match fs::read(path) {
        Ok(bytes) => decode_private::<Vec<Plan>>(&bytes)
            .filter(|list| validate_list(list).is_ok())
            .ok_or_else(|| "策略解密或校验失败，已禁止写入".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(_) => Err("无法读取策略，已禁止写入".into()),
    }
}

pub fn grouped(plans: &[Plan]) -> BTreeMap<&str, Vec<usize>> {
    let mut groups = BTreeMap::<&str, Vec<usize>>::new();
    for (i, plan) in plans.iter().enumerate() {
        groups.entry(&plan.code).or_default().push(i)
    }
    groups
}

pub fn validate_list(plans: &[Plan]) -> Result<(), &'static str> {
    for (i, p) in plans.iter().enumerate() {
        if !p.valid() {
            return Err("策略输入无效");
        }
        for other in &plans[..i] {
            if other.code != p.code {
                continue;
            }
            if other == p {
                return Err("已有相同策略，未重复添加");
            }
            if (p.cycle == Cycle::Confirmed && other.start <= p.start)
                || (other.cycle == Cycle::Confirmed && p.start <= other.start)
            {
                return Err("快捷导入持仓已含历史投入，后续加减仓或定投请从核对日之后开始");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisland_services::investment_prices::DailyPrice;
    fn history(rows: &[(&str, u64)]) -> History {
        History {
            name: "样例".into(),
            days: rows
                .iter()
                .map(|(date, price)| {
                    (
                        date.parse().unwrap(),
                        DailyPrice {
                            micros: *price,
                            distribution: false,
                        },
                    )
                })
                .collect(),
        }
    }
    fn plan(cycle: Cycle) -> Plan {
        Plan::from_fields("000001".into(), cycle, "10.01", "2026-01-31", "0", "").unwrap()
    }
    #[test]
    fn monthly_restores_original_anchor_and_recomputes_without_drift() {
        let h = history(&[
            ("2026-01-30", 1_000_000),
            ("2026-02-02", 1_000_000),
            ("2026-03-02", 1_000_000),
            ("2026-03-30", 3_000_000),
            ("2026-03-31", 2_000_000),
        ]);
        let p = plan(Cycle::Monthly);
        let e = calculate(&p, &h).unwrap();
        assert_eq!(e, calculate(&p, &h).unwrap());
        assert_eq!(
            (e.count, e.paid, e.units, e.value),
            (3, 3003, 25_030_000, 5006)
        );
    }
    #[test]
    fn daily_and_weekly_use_only_published_prices() {
        let h = history(&[
            ("2026-01-30", 1_000_000),
            ("2026-02-02", 1_000_000),
            ("2026-02-03", 1_000_000),
            ("2026-02-18", 1_000_000),
        ]);
        assert_eq!(calculate(&plan(Cycle::Daily), &h).unwrap().count, 3);
        let mut p = plan(Cycle::Weekly);
        assert_eq!(calculate(&p, &h).unwrap().count, 2);
        p.end = Some("2026-02-17".parse().unwrap());
        assert_eq!(calculate(&p, &h).unwrap().count, 1);
        assert_eq!(calculate(&plan(Cycle::Once), &h).unwrap().count, 1);
    }
    #[test]
    fn mixed_currency_and_fee_calculations_are_per_instrument() {
        let h = history(&[("2026-01-31", 20_000_000), ("2026-02-01", 21_000_000)]);
        let p =
            Plan::from_fields("usABC".into(), Cycle::Once, "101", "2026-01-31", "1", "").unwrap();
        assert_eq!(p.currency_symbol(), "$");
        let e = calculate(&p, &h).unwrap();
        assert_eq!((e.value, e.units, e.paid), (10500, 5_000_000, 10100));
        let actual = Plan::from_fields(
            "hk00001".into(),
            Cycle::Confirmed,
            "123.45",
            "2026-01-31",
            "6.123456",
            "",
        )
        .unwrap();
        assert_eq!(actual.currency_symbol(), "HK$");
        assert_eq!(calculate(&actual, &h).unwrap().value, 12859);
    }
    #[test]
    fn incomplete_history_or_distribution_does_not_invent_returns() {
        let p = plan(Cycle::Once);
        assert!(calculate(&p, &history(&[("2026-01-30", 1)])).is_err());
        assert!(calculate(&p, &history(&[("2026-02-02", 1)])).is_err());
        let mut h = history(&[("2026-01-31", 1_000_000), ("2026-02-02", 1_000_000)]);
        h.days.last_entry().unwrap().get_mut().distribution = true;
        assert!(calculate(&p, &h).is_err());
        let confirmed = Plan::from_fields(
            p.code.clone(),
            Cycle::Confirmed,
            "100",
            "2026-01-31",
            "50",
            "",
        )
        .unwrap();
        assert!(calculate(&confirmed, &h).is_err());
    }
    #[test]
    fn last_day_trades_do_not_change_the_previous_close_exposure() {
        let h = history(&[("2026-01-30", 1_000_000), ("2026-01-31", 2_000_000)]);
        let mut buy = plan(Cycle::Once);
        let sell = plan(Cycle::Sell);
        assert_eq!(calculate(&buy, &h).unwrap().today_diff, 0);
        assert!(holding(std::slice::from_ref(&sell), &[0], &h).is_err());
        buy.start = "2026-01-30".parse().unwrap();
        let (pos, _) = holding(&[sell, buy], &[0, 1], &h).unwrap();
        assert_eq!(pos.today_diff, 1001);
        assert_eq!(pos.units, 5_000_000);
    }

    #[test]
    fn future_buys_cannot_cover_an_earlier_oversale() {
        let h = history(&[("2026-01-30", 1_000_000), ("2026-01-31", 1_000_000)]);
        let mut sell = plan(Cycle::Sell);
        sell.start = "2026-01-30".parse().unwrap();
        assert_eq!(
            holding(&[plan(Cycle::Once), sell], &[0, 1], &h),
            Err("卖出超出持仓")
        );
    }

    #[test]
    fn rejects_invalid_or_overlapping_entries() {
        for amount in ["", "0", "0.001", "NaN", "-1"] {
            assert!(
                Plan::from_fields("000001".into(), Cycle::Daily, amount, "2026-01-31", "0", "")
                    .is_none()
            );
        }
        assert!(symbol("sh00001").is_none());
        assert!(symbol("usAAPL.X").is_none());
        let mut p = plan(Cycle::Daily);
        let actual = Plan::from_fields(
            p.code.clone(),
            Cycle::Confirmed,
            "100",
            "2026-01-31",
            "10",
            "",
        )
        .unwrap();
        assert!(validate_list(&[p.clone(), p.clone()]).is_err());
        assert!(validate_list(&[p.clone(), actual.clone()]).is_err());
        p.start = p.start.succ_opt().unwrap();
        assert!(validate_list(&[actual.clone(), p.clone()]).is_ok());
        assert_eq!(grouped(&[p, actual]).len(), 1);
    }
    #[test]
    fn protected_plan_file_roundtrip_and_damage_detection() {
        let path = std::env::temp_dir().join(format!("{}.json", uuid::Uuid::new_v4()));
        let list = vec![plan(Cycle::Weekly)];
        save_private(&path, &list).unwrap();
        assert_eq!(load(&path).unwrap(), list);
        let bytes = fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("000001"));
        let mut payload: Encrypted = serde_json::from_slice(&bytes).unwrap();
        payload.dpapi_v1[0] ^= 0xff;
        write_json_atomic(&path, &payload).unwrap();
        assert!(load(&path).is_err());
        fs::remove_file(path).unwrap();
    }
}
