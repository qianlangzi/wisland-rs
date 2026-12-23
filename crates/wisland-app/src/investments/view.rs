use super::{Portfolio, title};
use crate::{
    decimal::{decimal, money},
    plans::{self, Cycle, Estimate, Plan, calculate, grouped},
};
use chrono::NaiveDate;
use std::time::Instant;
use wisland_render::pages::stocks::{InvestmentRow, Investments, PortfolioSummary};
use wisland_services::investment_prices::History;

fn signed_money(cents: i128) -> String {
    if cents > 0 {
        format!("+{}", money(cents))
    } else {
        money(cents)
    }
}

pub(super) fn details(p: &Plan, h: Option<&History>, visible: bool) -> String {
    let mut text = format!(
        "{}  ({})\n{} · {} 起",
        title(&p.code, h),
        p.code,
        p.cycle.label(),
        p.start
    );
    if let Some(end) = p.end {
        text += &format!(" 至 {end}");
    }
    if visible {
        let label = match p.cycle {
            Cycle::Confirmed => "导入成本",
            Cycle::Sell => "卖出金额",
            Cycle::Once => "买入金额",
            _ => "每期定投",
        };
        text += &format!("\n{label}  {}{}", p.currency_symbol(), decimal(p.cents, 2));
    }
    if p.cycle != Cycle::Confirmed && p.fee_ppm > 0 {
        text += &format!("\n费率 {}%", decimal(p.fee_ppm, 4));
    }
    if let Some(h) = h {
        match calculate(p, h) {
            Ok(e) => {
                let (day, price) = h.days.last_key_value().unwrap();
                text += &format!("\n最新报价（{day}） {}", decimal(price.micros, 6));
                if p.cycle.recurring() {
                    text += &format!("\n已计入 {} 期", e.count);
                }
                if visible {
                    let sym = p.currency_symbol();
                    if p.cycle == Cycle::Sell {
                        text += &format!(
                            "\n卖出净额 {sym}{}\n卖出份额 {}",
                            money(-e.paid),
                            format_args!("{}.{:06}", -e.units / 1_000_000, -e.units % 1_000_000)
                        );
                        return text;
                    }
                    text += &format!(
                        "\n投入成本 {sym}{}\n当前市值 {sym}{}\n持有盈亏 {sym}{}\n单日估算 {sym}{}",
                        money(e.paid),
                        money(e.value),
                        signed_money(e.value - e.paid),
                        signed_money(e.today_diff),
                    );
                } else {
                    text += "\n金额已隐藏（点总持仓旁小眼睛可显示）";
                }
            }
            Err(reason) => {
                text.push('\n');
                text += reason;
            }
        }
    } else {
        text += "\n行情更新中…";
    }
    text
}

fn percentage(diff: i128, basis: i128) -> String {
    if basis > 0 {
        format!("{:+.2}%", diff as f64 * 100.0 / basis as f64)
    } else {
        String::new()
    }
}

#[derive(Default)]
struct Totals {
    paid: i128,
    value: i128,
    today: i128,
    previous: i128,
    currency: Option<&'static str>,
    last_date: Option<NaiveDate>,
    mixed: bool,
    incomplete: bool,
    inconsistent_dates: bool,
}

impl Totals {
    fn include(&mut self, symbol: &'static str, history: &History, e: &Estimate) {
        self.mixed |= self
            .currency
            .replace(symbol)
            .is_some_and(|prev| prev != symbol);
        self.inconsistent_dates |= history.days.len() < 2;
        if let Some((&day, _)) = history.days.last_key_value() {
            self.inconsistent_dates |= self.last_date.replace(day).is_some_and(|d| d != day);
        }
        self.paid += e.paid;
        self.value += e.value;
        self.today += e.today_diff;
        self.previous += e.previous_value;
    }

    fn summary(self, reveal: bool) -> PortfolioSummary {
        let unavailable = if reveal { "--" } else { "****" };
        let mut summary = PortfolioSummary {
            total_value: unavailable.into(),
            total_profit: unavailable.into(),
            today_profit: unavailable.into(),
            ..Default::default()
        };
        if self.mixed {
            summary.total_value = "多币种".into();
            return summary;
        }
        let Some(symbol) = self.currency.filter(|_| !self.incomplete) else {
            return summary;
        };
        let diff = self.value - self.paid;
        if reveal {
            summary.total_value = format!("{symbol}{}", money(self.value));
            summary.total_profit = signed_money(diff);
        }
        summary.total_positive = Some(diff >= 0);
        summary.total_pct = percentage(diff, self.paid);
        if !self.inconsistent_dates {
            if reveal {
                summary.today_profit = signed_money(self.today);
            }
            summary.today_positive = Some(self.today >= 0);
            summary.today_pct = percentage(self.today, self.previous);
        }
        summary
    }
}

impl Portfolio {
    pub(super) fn render(&self, v: &mut Investments) {
        let reveal = self.visible_until.is_some_and(|end| Instant::now() < end);
        v.revealed = reveal;
        if let Some(err) = &self.error {
            v.status = err.clone();
        }
        let mut totals = Totals::default();
        let rows = grouped(&self.plans)
            .into_iter()
            .map(|(code, indices)| self.row(code, &indices, reveal, &mut totals))
            .collect();
        v.replace_rows(rows);
        v.summary = totals.summary(reveal);
    }

    fn row(
        &self,
        code: &str,
        indices: &[usize],
        reveal: bool,
        totals: &mut Totals,
    ) -> InvestmentRow {
        let price = self.prices.get(code);
        let history = price.and_then(Option::as_ref);
        let sym = self.plans[indices[0]].currency_symbol();
        let has_dca = indices.iter().any(|&i| self.plans[i].cycle.recurring());
        let tag = if has_dca {
            "定投"
        } else if indices.len() > 1 {
            "多笔"
        } else {
            self.plans[indices[0]].cycle.short_label()
        };
        let mut row = InvestmentRow {
            title: title(code, history),
            subtitle: format!("{code} · {tag}"),
            amount: if reveal { "--".into() } else { "****".into() },
            metric: if price.is_some() {
                "暂无行情"
            } else {
                "更新中"
            }
            .into(),
            detail: String::new(),
            positive: None,
        };
        let Some(h) = history else {
            totals.incomplete = true;
            return row;
        };
        let (estimate, pending) = match plans::holding(&self.plans, indices, h) {
            Ok(result) => result,
            Err(reason) => {
                totals.incomplete = true;
                row.metric = reason.into();
                return row;
            }
        };
        if estimate.units == 0 {
            row.metric = if pending { "待报价" } else { "已清仓" }.into();
            return row;
        }
        let paid = estimate.paid;
        let value = estimate.value;
        totals.include(sym, h, &estimate);
        if pending {
            row.subtitle = format!("{code} · {tag} · 含待生效");
        }
        let diff = value - paid;
        row.positive = Some(diff >= 0);
        row.amount = if reveal {
            format!("{sym}{}", money(value))
        } else {
            "****".into()
        };
        if paid > 0 {
            row.metric = percentage(diff, paid);
        } else {
            row.metric = "已回本".into();
        }
        row.detail = if reveal {
            format!("{sym}{}", signed_money(diff))
        } else {
            "****".into()
        };
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisland_services::investment_prices::DailyPrice;

    #[test]
    fn different_quote_dates_only_suppress_daily_totals() {
        let mut totals = Totals::default();
        for last in ["2026-01-02", "2026-01-03"] {
            let history = History {
                name: String::new(),
                days: ["2026-01-01", last]
                    .map(|date| {
                        (
                            date.parse().unwrap(),
                            DailyPrice {
                                micros: 1000000,
                                distribution: false,
                            },
                        )
                    })
                    .into(),
            };
            totals.include(
                "¥",
                &history,
                &Estimate {
                    paid: 100,
                    value: 115,
                    today_diff: 15,
                    previous_value: 100,
                    ..Default::default()
                },
            );
        }
        let summary = totals.summary(true);
        assert_eq!(summary.total_profit, "+0.30");
        assert_eq!(summary.total_pct, "+15.00%");
        assert_eq!(summary.today_profit, "--");
        assert!(summary.today_pct.is_empty());
        assert_eq!(summary.today_positive, None);
    }
}
