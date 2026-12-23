use crate::{
    decimal::{decimal, decimal_units},
    frame_loop::AppState,
    plans::{self, Cycle, Plan},
};
use chrono::Local;
use wisland_win32::{StrategyEntry, prompt_strategy_form};

pub(super) fn strategy_entry(p: &Plan) -> StrategyEntry {
    let units = || p.units.map(|u| decimal(u, 6)).unwrap_or_default();
    StrategyEntry {
        code: p.code.clone(),
        kind: p.cycle as usize,
        amount: decimal(p.cents, 2),
        start: p.start.to_string(),
        extra: if p.cycle == Cycle::Confirmed {
            units()
        } else {
            decimal(p.fee_ppm, 4)
        },
        limit: if p.cycle == Cycle::Sell {
            units()
        } else {
            p.end.map(|d| d.to_string()).unwrap_or_default()
        },
    }
}

pub(super) fn parse_strategies(
    entries: &[StrategyEntry],
    today: chrono::NaiveDate,
) -> Result<Vec<Plan>, String> {
    let mut plans = Vec::with_capacity(entries.len());
    for entry in entries {
        let code =
            plans::symbol(&entry.code).ok_or("基金填 6 位数字，股票加 sh/sz/bj/hk/us 前缀")?;
        let &cycle = Cycle::ALL.get(entry.kind).ok_or("策略类型无效")?;
        let end = if cycle == Cycle::Sell {
            ""
        } else {
            &entry.limit
        };
        let mut plan =
            Plan::from_fields(code, cycle, &entry.amount, &entry.start, &entry.extra, end)
                .ok_or("请检查金额、日期、份额和费率")?;
        if cycle == Cycle::Sell && !entry.limit.is_empty() {
            plan.units = Some(decimal_units(&entry.limit, 6).ok_or("卖出份额无效")?);
        }
        if cycle == Cycle::Confirmed && plan.start > today {
            return Err(format!("核对日不能晚于今天（{today}）"));
        }
        plans.push(plan);
    }
    plans::validate_list(&plans)?;
    Ok(plans)
}

impl AppState<'_> {
    pub(crate) fn edit_plans_batch(&mut self) {
        if self.portfolio.error.is_some() {
            return;
        }
        let hwnd = self.window.hwnd();
        let today = Local::now().date_naive();
        let initial: Vec<_> = self.portfolio.plans.iter().map(strategy_entry).collect();

        let mut suggestions = Vec::new();
        if let Some(f) = &self.fund_quote {
            suggestions.push((f.code.clone(), f.name.clone()));
        }
        for s in &self.expanded.m4.stocks {
            if !suggestions.iter().any(|(c, _)| c == &s.code) {
                suggestions.push((s.code.clone(), s.name.clone()));
            }
        }

        let Some(entries) = prompt_strategy_form(
            hwnd,
            &today.to_string(),
            &initial,
            &suggestions,
            |entries| parse_strategies(entries, today).map(|_| ()),
        ) else {
            return;
        };

        let next = match parse_strategies(&entries, today) {
            Ok(next) => next,
            Err(msg) => {
                self.expanded.m4.investments.status = msg;
                return;
            }
        };
        match self.portfolio.save(next) {
            Ok(()) => {
                self.sync_stocks_watchlist();
                self.refresh_investments();
            }
            Err(e) => {
                self.expanded.m4.investments.status = e;
            }
        }
    }
}
