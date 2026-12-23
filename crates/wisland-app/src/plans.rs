mod estimate;
use crate::{decimal::decimal_units, private_json};
use chrono::{Datelike, NaiveDate};
pub use estimate::{Estimate, calculate, holding};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::Path};
use wisland_services::{fund_workflows::valid_code, stocks::normalize_stock_code};

pub const PATH: &str = "data/investment_plans.json";

pub use wisland_core::investment::Cycle;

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

pub fn load(path: &Path) -> Result<Vec<Plan>, String> {
    match private_json::load::<Vec<Plan>>(path) {
        Ok(plans) if validate_list(&plans).is_ok() => Ok(plans),
        Err(e) if e.kind() != io::ErrorKind::InvalidData => Err("无法读取策略，已禁止写入".into()),
        _ => Err("策略解密或校验失败，已禁止写入".into()),
    }
}

pub fn save(path: &Path, original: &[Plan], next: &[Plan]) -> Result<(), String> {
    validate_list(next)?;
    if load(path)? != original {
        return Err("记录已变更，请重启后再编辑".into());
    }
    private_json::save(path, &next)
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
    use wisland_services::investment_prices::{DailyPrice, History};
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
        save(&path, &[], &list).unwrap();
        assert!(save(&path, &[], &[]).is_err());
        assert_eq!(load(&path).unwrap(), list);
        let bytes = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("000001"));
        let mut payload: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        payload["dpapi_v1"][0] = (payload["dpapi_v1"][0].as_u64().unwrap() ^ 0xff).into();
        wisland_core::config::write_json_atomic(&path, &payload).unwrap();
        assert!(load(&path).is_err());
        let damaged = std::fs::read(&path).unwrap();
        assert!(save(&path, &list, &[]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        std::fs::remove_file(path).unwrap();
    }
}
