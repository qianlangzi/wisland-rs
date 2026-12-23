use crate::{decimal::decimal_units, private_json};
use std::{collections::BTreeMap, io, path::Path};

use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use wisland_services::fund_workflows::{PublishedNav, Simulation, SimulationRequest, Strategy};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Contribution {
    id: String,
    date: String,
    amount: String,
    shares: String,
}

pub type Ledger = BTreeMap<String, Vec<Contribution>>;

pub fn read_ledger(path: &Path) -> Result<Ledger, String> {
    private_json::load_with_legacy(path, |bytes| {
        let ledger = serde_json::from_slice::<Ledger>(bytes).ok()?;
        // An invalid DPAPI envelope with an empty byte array also parses as a map.
        (!ledger.contains_key("dpapi_v1")).then_some(ledger)
    })
    .map_err(|error| match error.kind() {
        io::ErrorKind::InvalidData => "定投记录无法读取或解密".into(),
        _ => "无法读取定投记录".into(),
    })
}

pub fn edit_text(entries: &[Contribution]) -> String {
    entries
        .iter()
        .map(|entry| format!("{} {} {}", entry.date, entry.amount, entry.shares))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn replace_entries(
    path: &Path,
    code: &str,
    original: &[Contribution],
    text: &str,
) -> Result<Ledger, String> {
    let mut ledger = read_ledger(path)?;
    let mut previous = ledger.remove(code).unwrap_or_default();
    if previous != original {
        return Err("定投记录有更新，请重新打开编辑".into());
    }
    let mut entries = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.is_empty() {
            continue;
        }
        let entry = match fields.as_slice() {
            [date, amount, shares] => date
                .parse::<NaiveDate>()
                .ok()
                .filter(|date| {
                    *date <= Local::now().date_naive()
                        && decimal_units(amount, 2).is_some_and(|value| value > 0)
                        && decimal_units(shares, 6).is_some_and(|value| value > 0)
                })
                .map(|date| Contribution {
                    id: String::new(),
                    date: date.to_string(),
                    amount: (*amount).into(),
                    shares: (*shares).into(),
                }),
            _ => None,
        }
        .ok_or_else(|| {
            format!(
                "第 {} 行无效，请使用日期、金额和份额，三项以空格分开",
                index + 1
            )
        })?;
        let match_index = previous.iter().position(|existing| {
            existing.date == entry.date
                && existing.amount == entry.amount
                && existing.shares == entry.shares
        });
        entries.push(match match_index {
            Some(index) => previous.remove(index),
            None => Contribution {
                id: uuid::Uuid::new_v4().to_string(),
                ..entry
            },
        });
    }
    entries.sort_by(|left, right| left.date.cmp(&right.date));
    if !entries.is_empty() {
        ledger.insert(code.into(), entries);
    }
    private_json::save(path, &ledger)?;
    Ok(ledger)
}

pub fn ledger_lines(
    result: Result<Ledger, String>,
    code: &str,
    nav: Option<&PublishedNav>,
) -> Vec<String> {
    let ledger = match result {
        Ok(ledger) => ledger,
        Err(error) => return vec![error],
    };
    let Some(entries) = ledger.get(code).filter(|entries| !entries.is_empty()) else {
        return vec![if code.is_empty() {
            "请先查询基金".into()
        } else {
            format!("{code} 暂无定投记录")
        }];
    };
    let total = entries
        .iter()
        .try_fold((0_u64, 0_u64), |(amount, shares), entry| {
            Some((
                amount.checked_add(decimal_units(&entry.amount, 2)?)?,
                shares.checked_add(decimal_units(&entry.shares, 6)?)?,
            ))
        });
    let Some((amount, shares)) = total else {
        return vec!["定投记录中存在无效数值".into()];
    };
    let (amount, shares) = (amount as f64 / 100.0, shares as f64 / 1e6);
    let mut lines = vec![
        format!("{code} · 共 {} 笔", entries.len()),
        format!("投入 ¥{amount:.2} · 份额 {shares:.6}"),
    ];
    if let Some(nav) = nav.filter(|nav| nav.code == code) {
        let market = shares * nav.nav;
        lines.push(format!(
            "{} 市值 ¥{market:.2} · 盈亏 ¥{:+.2}",
            nav.date,
            market - amount
        ));
    }
    lines.extend(
        entries
            .iter()
            .rev()
            .take(5)
            .map(|entry| format!("{}    ¥{}    {} 份", entry.date, entry.amount, entry.shares)),
    );
    lines
}

pub fn simulation_request(text: &str) -> Result<SimulationRequest, String> {
    let fields: Vec<_> = text.split_whitespace().collect();
    let [start, end, budget, fee] = fields.as_slice() else {
        return Err("请填写起始日期、结束日期、总预算和申购费率".into());
    };
    let start: NaiveDate = start.parse().map_err(|_| "起始日期无效")?;
    let end = end.parse().map_err(|_| "结束日期无效")?;
    if start > end || end > Local::now().date_naive() {
        return Err("请填写有效的历史日期区间".into());
    }
    let budget_cents = decimal_units(budget, 2)
        .filter(|value| *value > 0)
        .ok_or("总预算必须大于零，最多两位小数")?;
    let fee = decimal_units(fee, 4)
        .filter(|value| *value < 1_000_000)
        .ok_or("请输入小于 100 的申购费率百分数")?;
    Ok(SimulationRequest {
        start,
        end,
        budget_cents,
        fee_percent: fee as f64 / 10_000.0,
    })
}

pub fn simulation_lines(code: &str, result: Simulation) -> Vec<String> {
    let format = |label: &str, stats: Strategy| {
        format!(
            "{label} · {} 笔\n期末 ¥{:.2} · 手续费 ¥{:.2} · 最大回撤 {:.2}%",
            stats.orders, stats.final_value, stats.fees, stats.drawdown
        )
    };
    vec![
        format!("{code} · {} 至 {}", result.first, result.last),
        format("每周定投", result.weekly),
        format("每月定投", result.monthly),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn legacy_ledger_migrates_only_on_save_and_keeps_other_funds() {
        let path = std::env::temp_dir().join(format!("{}.json", uuid::Uuid::new_v4()));
        let original =
            br#"{"000001":[{"id":"keep","date":"2020-01-01","amount":"10","shares":"2"}]}"#;
        fs::write(&path, original).unwrap();
        let first = read_ledger(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        let saved = replace_entries(&path, "000002", &[], "2020-01-02 30 4").unwrap();
        assert_eq!(first["000001"], saved["000001"]);
        assert_eq!(read_ledger(&path).unwrap(), saved);
        assert!(!fs::read_to_string(&path).unwrap().contains("000001"));
        assert!(replace_entries(&path, "000002", &[], "").is_err());
        assert_eq!(read_ledger(&path).unwrap(), saved);
        fs::write(&path, br#"{"dpapi_v1":[]}"#).unwrap();
        assert!(read_ledger(&path).is_err());
        fs::remove_file(path).unwrap();
    }
}
