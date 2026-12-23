use crate::{
    config_sync::extract_string_list,
    frame_loop::AppState,
    plans::{self, Cycle, Plan, calculate, decimal, grouped, money},
    settings_input::choose,
    workers::{AsyncMsg, spawn_stocks},
};
use chrono::Local;
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};
use tracing::warn;
use wisland_render::{
    FundWatchView, PageKey, StockRowView,
    pages::stocks::{InvestmentRow, Investments, PortfolioSummary},
};
use wisland_services::{
    fund_workflows::valid_code,
    investment_prices::{self, History},
};
use wisland_win32::{StrategyEntry, prompt_strategy_form};

#[derive(Default)]
pub(crate) struct Portfolio {
    plans: Vec<Plan>,
    pub(crate) watched_funds: Vec<String>,
    error: Option<String>,
    prices: BTreeMap<String, Option<History>>,
    generation: u64,
    task: Option<tokio::task::JoinHandle<()>>,
    last: Option<Instant>,
    visible_until: Option<Instant>,
}

fn title(code: &str, h: Option<&History>) -> String {
    h.map(|x| x.name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| code.into())
}

fn signed_money(cents: i128) -> String {
    if cents > 0 {
        format!("+{}", money(cents))
    } else {
        money(cents)
    }
}

fn details(p: &Plan, h: Option<&History>, visible: bool) -> String {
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
                if matches!(p.cycle, Cycle::Daily | Cycle::Weekly | Cycle::Monthly) {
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

fn strategy_entry(p: &Plan) -> StrategyEntry {
    let units = || p.units.map(|u| decimal(u, 6)).unwrap_or_default();
    StrategyEntry {
        code: p.code.clone(),
        kind: Cycle::ALL
            .iter()
            .position(|&c| c == p.cycle)
            .expect("all cycles have a form option"),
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

fn parse_strategies(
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
            plan.units = Some(crate::funds::decimal_units(&entry.limit, 6).ok_or("卖出份额无效")?);
        }
        if cycle == Cycle::Confirmed && plan.start > today {
            return Err(format!("核对日不能晚于今天（{today}）"));
        }
        plans.push(plan);
    }
    plans::validate_list(&plans)?;
    Ok(plans)
}

impl Portfolio {
    pub(crate) fn open(
        view: &mut Investments,
        mut watched_funds: Vec<String>,
        last_fund: &str,
    ) -> Self {
        watched_funds.retain(|code| valid_code(code));
        if valid_code(last_fund) {
            watched_funds.push(last_fund.to_owned());
        }
        watched_funds.sort();
        watched_funds.dedup();
        let mut this = Self {
            watched_funds,
            ..Default::default()
        };
        match plans::load(Path::new(plans::PATH)) {
            Ok(plans) => this.plans = plans,
            Err(e) => this.error = Some(e),
        }
        this.render(view);
        this
    }

    fn codes(&self) -> Vec<String> {
        let mut codes = self.watched_funds.clone();
        codes.extend(self.plans.iter().map(|p| p.code.clone()));
        codes.sort();
        codes.dedup();
        codes
    }

    pub(crate) fn has_plan(&self, code: &str) -> bool {
        self.plans.iter().any(|p| p.code == code)
    }

    pub(crate) fn fund_trend_points(&self, code: &str) -> Option<Vec<f32>> {
        self.prices.get(code)?.as_ref()?.recent_points()
    }

    fn fund_watchlist_rows(&self, fund_watch: &FundWatchView) -> Vec<StockRowView> {
        let codes = self.codes();
        codes
            .into_iter()
            .filter(|code| valid_code(code))
            .map(|code| {
                if let Some(Some(h)) = self.prices.get(&code)
                    && let Some((_, close)) = h.days.last_key_value()
                {
                    let nav = close.micros as f64 / 1_000_000.0;
                    let prev = h
                        .days
                        .iter()
                        .rev()
                        .nth(1)
                        .map(|(_, p)| p.micros as f64 / 1_000_000.0)
                        .unwrap_or(0.0);
                    let (pct_text, is_up) = if prev > 0.0 {
                        let pct = (nav - prev) * 100.0 / prev;
                        (format!("{pct:+.2}%"), pct >= 0.0)
                    } else {
                        ("--".into(), true)
                    };
                    return StockRowView {
                        name: title(&code, Some(h)),
                        sym: code.clone(),
                        code,
                        market: "fund".into(),
                        price: format!("{nav:.4}"),
                        prev_close: prev as f32,
                        pct_text,
                        is_up,
                    };
                }
                if code == fund_watch.code && !fund_watch.nav_text.is_empty() {
                    let prev = fund_watch
                        .recent_navs
                        .iter()
                        .rev()
                        .nth(1)
                        .copied()
                        .unwrap_or(0.0);
                    return StockRowView {
                        name: if fund_watch.name.is_empty() {
                            code.clone()
                        } else {
                            fund_watch.name.clone()
                        },
                        sym: code.clone(),
                        code,
                        market: "fund".into(),
                        price: fund_watch.nav_text.clone(),
                        prev_close: prev,
                        pct_text: if fund_watch.change_text.is_empty() {
                            "--".into()
                        } else {
                            fund_watch.change_text.clone()
                        },
                        is_up: fund_watch.is_up.unwrap_or(true),
                    };
                }
                StockRowView {
                    name: code.clone(),
                    sym: code.clone(),
                    code,
                    market: "fund".into(),
                    price: "--".into(),
                    prev_close: 0.0,
                    pct_text: "--".into(),
                    is_up: true,
                }
            })
            .collect()
    }

    fn render(&self, v: &mut Investments) {
        let reveal = self.visible_until.is_some_and(|end| Instant::now() < end);
        v.revealed = reveal;
        if let Some(err) = &self.error {
            v.status = err.clone();
        }

        let mut total_paid: i128 = 0;
        let mut total_value: i128 = 0;
        let mut total_today: i128 = 0;
        let mut previous_value = 0;
        let mut currency = None;
        let mut mixed = false;
        let mut incomplete = false;
        let mut last_date = None;
        let mut comparable = true;

        let groups = grouped(&self.plans);
        v.watch = groups
            .iter()
            .map(|(code, indices)| {
                let price = self.prices.get(*code);
                let history = price.and_then(Option::as_ref);
                let sym = self.plans[indices[0]].currency_symbol();
                let has_dca = indices.iter().any(|&i| {
                    matches!(
                        self.plans[i].cycle,
                        Cycle::Daily | Cycle::Weekly | Cycle::Monthly
                    )
                });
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
                    incomplete = true;
                    return row;
                };
                let (estimate, pending) = match plans::holding(&self.plans, indices, h) {
                    Ok(result) => result,
                    Err(reason) => {
                        incomplete = true;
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
                mixed |= currency.replace(sym).is_some_and(|prev| prev != sym);
                if let Some((&day, _)) = h.days.last_key_value() {
                    comparable &=
                        h.days.len() >= 2 && last_date.replace(day).is_none_or(|d| d == day);
                }
                if pending {
                    row.subtitle = format!("{code} · {tag} · 含待生效");
                }
                let diff = value - paid;
                total_paid += paid;
                total_value += value;
                total_today += estimate.today_diff;
                previous_value += estimate.previous_value;

                row.positive = Some(diff >= 0);
                row.amount = if reveal {
                    format!("{sym}{}", money(value))
                } else {
                    "****".into()
                };
                if paid > 0 {
                    let pct = diff as f64 * 100.0 / paid as f64;
                    row.metric = format!("{pct:+.2}%");
                } else {
                    row.metric = "已回本".into();
                }
                row.detail = if reveal {
                    format!("{sym}{}", signed_money(diff))
                } else {
                    "****".into()
                };
                row
            })
            .collect();

        let total_diff = total_value - total_paid;
        let unavailable = if reveal { "--" } else { "****" };
        let mut summary = PortfolioSummary {
            total_value: unavailable.into(),
            total_profit: unavailable.into(),
            today_profit: unavailable.into(),
            ..Default::default()
        };
        if mixed {
            summary.total_value = "多币种".into();
        } else if !incomplete && let Some(sym) = currency {
            if reveal {
                summary.total_value = format!("{sym}{}", money(total_value));
                summary.total_profit = signed_money(total_diff);
            }
            summary.total_positive = Some(total_diff >= 0);
            if total_paid > 0 {
                summary.total_pct =
                    format!("{:+.2}%", total_diff as f64 * 100.0 / total_paid as f64);
            }
            if comparable {
                if reveal {
                    summary.today_profit = signed_money(total_today);
                }
                summary.today_positive = Some(total_today >= 0);
                if previous_value > 0 {
                    summary.today_pct = format!(
                        "{:+.2}%",
                        total_today as f64 * 100.0 / previous_value as f64
                    );
                }
            }
        }
        v.summary = summary;
        v.page = v.page.min(v.watch.len().saturating_sub(1) / 4);
    }

    fn save(&mut self, next: Vec<Plan>) -> Result<(), String> {
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        let path = Path::new(plans::PATH);
        if plans::load(path)? != self.plans {
            return Err("记录已变更，请重启后再编辑".into());
        }
        plans::save_private(path, &next)?;
        self.plans = next;
        Ok(())
    }
}

impl AppState<'_> {
    pub(crate) fn save_fund_watchlist(&mut self) {
        self.config.set(
            "stocks.fund_watchlist",
            serde_json::json!(self.portfolio.watched_funds),
        );
        self.config.set(
            "stocks.fund_code",
            serde_json::json!(self.expanded.m4.fund_watch.code),
        );
        if let Err(error) = self.config.save(&self.config_path) {
            warn!(%error, "could not save fund watchlist");
            self.expanded.m4.stock_status = "基金自选保存失败".into();
        }
    }

    pub(crate) fn sync_fund_rows(&mut self) {
        self.expanded.m4.stocks.retain(|s| s.market != "fund");
        let fund_rows = self
            .portfolio
            .fund_watchlist_rows(&self.expanded.m4.fund_watch);
        self.expanded.m4.stocks.extend(fund_rows);
    }

    pub(crate) fn tick_investments(&mut self, active: bool, now: Instant) {
        let m = &mut self.expanded.m4;
        let on_portfolio = active && m.stock_subtab == 1;
        let needs_prices = active && matches!(m.stock_subtab, 0 | 1);
        if self
            .portfolio
            .visible_until
            .is_some_and(|end| !on_portfolio || now >= end)
        {
            self.portfolio.visible_until = None;
            self.portfolio.render(&mut m.investments);
            self.dirty = true;
        }
        if needs_prices
            && !(self.portfolio.plans.is_empty() && self.portfolio.watched_funds.is_empty())
            && self
                .portfolio
                .last
                .is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(300))
            && self.portfolio.task.as_ref().is_none_or(|t| t.is_finished())
        {
            self.refresh_investments();
        }
    }

    pub(crate) fn toggle_investment_privacy(&mut self) {
        let p = &mut self.portfolio;
        p.visible_until = if p.visible_until.is_some() {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(30))
        };
        p.render(&mut self.expanded.m4.investments);
    }

    pub(crate) fn refresh_investments(&mut self) {
        let p = &mut self.portfolio;
        if let Some(task) = p.task.take() {
            task.abort();
        }
        p.generation += 1;
        let id = p.generation;
        p.last = Some(Instant::now());
        let codes = p.codes();
        let view = &mut self.expanded.m4.investments;
        view.status.clear();
        p.prices.clear();
        p.render(view);
        self.sync_fund_rows();
        self.dirty = true;
        if codes.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        self.portfolio.task = Some(self.rt.spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            for code in codes {
                if requests.len() >= 4 {
                    requests.join_next().await;
                }
                let sender = tx.clone();
                requests.spawn(async move {
                    let mut result = investment_prices::fetch(&code).await;
                    if result.is_none() {
                        tokio::time::sleep(Duration::from_millis(900)).await;
                        result = investment_prices::fetch(&code).await;
                    }
                    let _ = sender.send(AsyncMsg::InvestmentPrice(id, code, result));
                });
            }
            while requests.join_next().await.is_some() {}
        }));
    }

    pub(crate) fn receive_investment_price(
        &mut self,
        id: u64,
        code: String,
        result: Option<History>,
    ) {
        if self.portfolio.generation != id {
            return;
        }
        self.portfolio.prices.insert(code.clone(), result);
        self.portfolio.render(&mut self.expanded.m4.investments);
        self.sync_fund_rows();
        if valid_code(&code)
            && self
                .expanded
                .m4
                .stock_selected
                .as_deref()
                .is_some_and(|sel| sel == code)
            && let Some(pts) = self.portfolio.fund_trend_points(&code)
        {
            self.expanded.m4.stock_minute_points = pts;
            self.expanded.m4.stock_minute_loading = false;
        }
        self.dirty = true;
    }

    pub(crate) fn open_plan_row(&mut self, index: usize) {
        let v = &self.expanded.m4.investments;
        let hwnd = self.window.hwnd();
        let groups = grouped(&self.portfolio.plans);
        let Some((code, indices)) = groups.iter().nth(index) else {
            return;
        };
        let h = self.portfolio.prices.get(*code).and_then(Option::as_ref);
        let body = indices
            .iter()
            .map(|&i| details(&self.portfolio.plans[i], h, v.revealed))
            .collect::<Vec<_>>()
            .join("\n\n");
        match choose(
            self.window,
            &[
                "查看持仓分析".into(),
                "批量配置策略".into(),
                "刷新行情".into(),
            ],
        ) {
            Some(0) => wisland_win32::view_text_until(
                hwnd,
                &format!("{} · 持仓分析", title(code, h)),
                &body,
                self.portfolio.visible_until,
            ),
            Some(1) => self.edit_plans_batch(),
            Some(2) => self.refresh_investments(),
            _ => {}
        }
    }

    fn sync_stocks_watchlist(&mut self) {
        let mut list = extract_string_list(&self.config, "stocks.watchlist");
        let mut changed = false;
        for plan in &self.portfolio.plans {
            if !valid_code(&plan.code) && !list.iter().any(|c| c.eq_ignore_ascii_case(&plan.code)) {
                list.push(plan.code.clone());
                changed = true;
            }
        }
        if !changed {
            return;
        }
        self.config.set("stocks.watchlist", serde_json::json!(list));
        if let Err(error) = self.config.save(&self.config_path) {
            warn!(%error, "could not sync stock plans to watchlist");
        }
        self.stocks_worker.abort();
        self.stocks_worker = spawn_stocks(
            &self.rt,
            &self.config,
            self.expanded.visible_tabs.contains(&PageKey::Stocks),
            &self.stocks_wake,
            &self.tx,
        );
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watchlist_merges_explicit_funds_and_plans_without_stock_rows() {
        let p = Portfolio {
            watched_funds: vec!["000001".into(), "000002".into()],
            plans: ["000002", "000003", "sh600000"]
                .map(|code| {
                    Plan::from_fields(code.into(), Cycle::Once, "10", "2026-01-01", "", "").unwrap()
                })
                .into(),
            ..Default::default()
        };
        let rows = p.fund_watchlist_rows(&FundWatchView::default());
        assert_eq!(
            rows.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(),
            ["000001", "000002", "000003"]
        );
    }

    #[test]
    fn upcoming_plan_does_not_hide_or_inflate_current_holdings() {
        let actual = Plan::from_fields(
            "000001".into(),
            Cycle::Confirmed,
            "100",
            "2026-02-01",
            "100",
            "",
        )
        .unwrap();
        let future =
            Plan::from_fields("000001".into(), Cycle::Weekly, "50", "2026-03-01", "0", "").unwrap();
        let mut p = Portfolio {
            plans: vec![actual, future],
            ..Default::default()
        };
        p.prices.insert(
            "000001".into(),
            Some(History {
                name: "测试基金".into(),
                days: [(
                    "2026-02-02".parse().unwrap(),
                    investment_prices::DailyPrice {
                        micros: 1_050_000,
                        distribution: false,
                    },
                )]
                .into(),
            }),
        );
        let mut view = Investments::default();
        p.render(&mut view);
        assert_eq!(view.watch.len(), 1);
        assert_eq!(view.watch[0].metric, "+5.00%");
        assert!(view.watch[0].subtitle.contains("待生效"));
    }

    #[test]
    fn private_view_excludes_cash_and_quantity_even_in_detail_text() {
        let actual = Plan::from_fields(
            "000001".into(),
            Cycle::Confirmed,
            "867.52",
            "2026-02-01",
            "300.123456",
            "",
        )
        .unwrap();
        let h = History {
            name: "隐私测试".into(),
            days: [(
                "2026-02-02".parse().unwrap(),
                investment_prices::DailyPrice {
                    micros: 2_000_000,
                    distribution: false,
                },
            )]
            .into(),
        };
        let mut p = Portfolio::default();
        p.plans.push(actual.clone());
        p.prices.insert(actual.code.clone(), Some(h.clone()));
        let mut v = Investments::default();
        p.render(&mut v);
        assert_eq!(v.watch.len(), 1);
        assert!(v.watch[0].metric.contains('%'));
        let hidden = format!("{v:?} {}", details(&actual, Some(&h), false));
        for s in ["867.52", "300.123456", "600.25", "-267.27"] {
            assert!(!hidden.contains(s));
        }
        p.visible_until = Some(Instant::now() + Duration::from_secs(30));
        p.render(&mut v);
        assert!(v.watch[0].amount.contains("600.25"));
    }

    #[test]
    fn form_preserves_all_cycles_end_dates_and_explicit_units() {
        let today = "2026-12-23".parse().unwrap();
        let mut plans = Vec::new();
        for (i, cycle) in Cycle::ALL.into_iter().enumerate() {
            let end = if i >= 3 { "2026-12-31" } else { "" };
            let mut p =
                Plan::from_fields(format!("{i:06}"), cycle, "100", "2026-01-01", "0.15", end)
                    .unwrap();
            if cycle == Cycle::Sell {
                p.units = Some(12345678);
            }
            plans.push(p);
        }
        let mut entries: Vec<_> = plans.iter().map(strategy_entry).collect();
        assert_eq!(parse_strategies(&entries, today).unwrap(), plans);
        entries.push(entries[0].clone());
        assert!(parse_strategies(&entries, today).is_err());
    }

    #[test]
    fn foreign_currency_is_never_summed_as_yuan_or_with_missing_quotes() {
        let mut p = Portfolio {
            visible_until: Some(Instant::now() + Duration::from_secs(30)),
            ..Default::default()
        };
        let mut v = Investments::default();
        for code in ["usABC", "hk00001"] {
            p.plans.push(
                Plan::from_fields(code.into(), Cycle::Once, "100", "2026-01-01", "", "").unwrap(),
            );
            p.render(&mut v);
            assert_eq!(v.summary.total_value, "--");
            p.prices.insert(
                code.into(),
                Some(History {
                    name: code.into(),
                    days: [(
                        "2026-01-01".parse().unwrap(),
                        investment_prices::DailyPrice {
                            micros: 1000000,
                            distribution: false,
                        },
                    )]
                    .into(),
                }),
            );
            p.render(&mut v);
            if code == "usABC" {
                assert_eq!(v.summary.total_value, "$100.00");
            }
        }
        assert_eq!(v.summary.total_value, "多币种");
        assert_eq!(v.summary.total_profit, "--");
        assert!(v.summary.total_pct.is_empty());
    }

    #[test]
    fn quick_import_without_shares_and_sell_reduce_holding_cleanly() {
        let imported = Plan::from_fields(
            "000001".into(),
            Cycle::Confirmed,
            "1000",
            "2026-02-01",
            "",
            "",
        )
        .unwrap();
        let sell =
            Plan::from_fields("000001".into(), Cycle::Sell, "550", "2026-02-02", "0", "").unwrap();
        let h = History {
            name: "减仓测试".into(),
            days: [
                (
                    "2026-02-01".parse().unwrap(),
                    investment_prices::DailyPrice {
                        micros: 1_000_000,
                        distribution: false,
                    },
                ),
                (
                    "2026-02-02".parse().unwrap(),
                    investment_prices::DailyPrice {
                        micros: 1_100_000,
                        distribution: false,
                    },
                ),
            ]
            .into(),
        };
        let mut p = Portfolio {
            plans: vec![imported, sell],
            ..Default::default()
        };
        p.prices.insert("000001".into(), Some(h));
        p.visible_until = Some(Instant::now() + Duration::from_secs(30));
        let mut v = Investments::default();
        p.render(&mut v);
        assert_eq!(v.watch.len(), 1);
        // Imported 1000 @ 1.00 = 1000 units; sold 550 @ 1.10 = 500 units -> 500 units left = 550 value, net paid = 450, profit = +100
        assert_eq!(v.watch[0].amount, "¥550.00");
        assert_eq!(v.watch[0].detail, "¥+100.00");
        assert_eq!(v.summary.total_value, "¥550.00");
        assert_eq!(v.summary.today_profit, "+100.00");
    }
}
