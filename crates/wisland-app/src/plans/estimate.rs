//! Recompute positions from immutable plans and published quotes.
use super::{Cycle, Plan};
use chrono::{Datelike, Days, Months, NaiveDate};
use std::collections::BTreeMap;
use wisland_services::{fund_workflows::valid_code, investment_prices::History};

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
