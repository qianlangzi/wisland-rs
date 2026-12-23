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
    PageKey,
    pages::stocks::{InvestmentRow, Investments, PortfolioSummary},
};
use wisland_services::{
    fund_workflows::valid_code,
    investment_prices::{self, History},
};
use wisland_win32::{confirm_choice, prompt_text, view_text};

#[derive(Default)]
pub(crate) struct Portfolio {
    plans: Vec<Plan>,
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

fn currency_symbol(code: &str) -> &'static str {
    if code.starts_with("us") {
        "$"
    } else if code.starts_with("hk") {
        "HK$"
    } else {
        "¥"
    }
}

fn signed_money(cents: i128) -> String {
    if cents > 0 {
        format!("+{}", money(cents))
    } else {
        money(cents)
    }
}

fn terms(p: &Plan, visible: bool) -> String {
    if !visible {
        return "****".into();
    }
    format!("{}{}", currency_symbol(&p.code), decimal(p.cents, 2))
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
        text += &format!("\n{label}  {}", terms(p, true));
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
                    let sym = currency_symbol(&p.code);
                    text += &format!(
                        "\n投入成本 {sym}{}\n当前市值 {sym}{}\n持有盈亏 {sym}{}\n今日估算 {sym}{}",
                        money(e.paid),
                        money(e.value),
                        signed_money(e.value - e.paid),
                        signed_money(e.today_diff),
                    );
                } else {
                    text += "\n金额已开启隐私隐藏（点页面小眼睛可显示）";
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

impl Portfolio {
    pub(crate) fn open(view: &mut Investments) -> Self {
        let mut this = Self::default();
        match plans::load(Path::new(plans::PATH)) {
            Ok(plans) => this.plans = plans,
            Err(e) => this.error = Some(e),
        }
        this.render(view);
        this
    }

    fn render(&self, v: &mut Investments) {
        let reveal = self.visible_until.is_some();
        v.revealed = reveal;
        if let Some(err) = &self.error {
            v.status = err.clone();
        }

        let mut total_paid: i128 = 0;
        let mut total_value: i128 = 0;
        let mut total_today: i128 = 0;
        let mut valued_groups = 0usize;

        let groups = grouped(&self.plans);
        v.watch = groups
            .iter()
            .map(|(code, indices)| {
                let price = self.prices.get(*code);
                let history = price.and_then(Option::as_ref);
                let sym = currency_symbol(code);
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
                    self.plans[indices[0]].cycle.label()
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
                let Some(h) = history else { return row };
                let mut paid: i128 = 0;
                let mut value: i128 = 0;
                let mut units: i128 = 0;
                let mut today_diff: i128 = 0;
                let mut pending = false;
                for &i in indices {
                    let plan = &self.plans[i];
                    if h.days
                        .last_key_value()
                        .is_some_and(|(&day, _)| plan.start > day)
                    {
                        pending = true;
                        continue;
                    }
                    match calculate(plan, h) {
                        Ok(e) => {
                            paid += e.paid;
                            value += e.value;
                            units += e.units;
                            today_diff += e.today_diff;
                        }
                        Err(reason) => {
                            row.metric = reason.into();
                            return row;
                        }
                    }
                }
                if units <= 0 && paid <= 0 {
                    row.metric = if pending { "待报价" } else { "已清仓" }.into();
                    return row;
                }
                if pending {
                    row.subtitle = format!("{code} · {tag} · 含待生效");
                }
                let diff = value - paid;
                total_paid += paid.max(0);
                total_value += value.max(0);
                total_today += today_diff;
                valued_groups += 1;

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

        v.plans = self
            .plans
            .iter()
            .map(|p| {
                let history = self.prices.get(&p.code).and_then(Option::as_ref);
                let sym = currency_symbol(&p.code);
                let mut row = InvestmentRow {
                    title: title(&p.code, history),
                    subtitle: format!("{} · {} · {}", p.code, p.cycle.label(), p.start),
                    amount: terms(p, reveal),
                    metric: p.cycle.label().into(),
                    detail: if p.end.is_some() {
                        format!("至 {}", p.end.unwrap())
                    } else {
                        String::new()
                    },
                    positive: None,
                };
                if let Some(h) = history
                    && let Ok(e) = calculate(p, h)
                {
                    if p.cycle == Cycle::Sell {
                        row.metric = "已卖出".into();
                        row.detail = if reveal {
                            format!("{sym}{}", money(-e.paid))
                        } else {
                            "****".into()
                        };
                    } else if e.paid > 0 {
                        let diff = e.value - e.paid;
                        let pct = diff as f64 * 100.0 / e.paid as f64;
                        row.positive = Some(diff >= 0);
                        row.amount = if reveal {
                            format!("{sym}{}", money(e.value))
                        } else {
                            "****".into()
                        };
                        row.metric = format!("{pct:+.2}%");
                        row.detail = if reveal {
                            format!("{sym}{}", signed_money(diff))
                        } else {
                            "****".into()
                        };
                    }
                }
                row
            })
            .collect();

        let total_diff = total_value - total_paid;
        let prev_total = (total_value - total_today).max(0);
        v.summary = if valued_groups > 0 {
            PortfolioSummary {
                total_value: if reveal {
                    format!("¥{}", money(total_value))
                } else {
                    "****".into()
                },
                total_profit: if reveal {
                    signed_money(total_diff)
                } else {
                    "****".into()
                },
                total_pct: if total_paid > 0 {
                    format!("{:+.2}%", total_diff as f64 * 100.0 / total_paid as f64)
                } else {
                    String::new()
                },
                total_positive: Some(total_diff >= 0),
                today_profit: if reveal {
                    signed_money(total_today)
                } else {
                    "****".into()
                },
                today_pct: if prev_total > 0 {
                    format!("{:+.2}%", total_today as f64 * 100.0 / prev_total as f64)
                } else {
                    String::new()
                },
                today_positive: Some(total_today >= 0),
                holding_count: groups.len(),
            }
        } else {
            PortfolioSummary {
                total_value: if reveal { "¥0.00".into() } else { "****".into() },
                total_profit: if reveal { "0.00".into() } else { "****".into() },
                total_pct: String::new(),
                total_positive: None,
                today_profit: if reveal { "0.00".into() } else { "****".into() },
                today_pct: String::new(),
                today_positive: None,
                holding_count: groups.len(),
            }
        };

        for (page, len) in v.page.iter_mut().zip([v.watch.len(), v.plans.len()]) {
            *page = (*page).min(len.saturating_sub(1) / 4);
        }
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
        self.prices
            .retain(|code, _| self.plans.iter().any(|p| &p.code == code));
        Ok(())
    }
}

impl AppState<'_> {
    pub(crate) fn tick_investments(&mut self, active: bool, now: Instant) {
        let m = &mut self.expanded.m4;
        let visible = active
            && matches!(m.stock_subtab, 1 | 2)
            && !(m.stock_subtab == 1 && m.investments.lookup);
        if self
            .portfolio
            .visible_until
            .is_some_and(|end| !visible || now >= end)
        {
            self.portfolio.visible_until = None;
            self.portfolio.render(&mut m.investments);
            self.dirty = true;
        }
        if visible
            && !self.portfolio.plans.is_empty()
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
            // Stays visible until toggled off or leaving the stocks page (10 min safety cap)
            Some(Instant::now() + Duration::from_secs(600))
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
        let codes: Vec<String> = grouped(&p.plans).into_keys().map(str::to_owned).collect();
        let view = &mut self.expanded.m4.investments;
        view.status.clear();
        p.prices.clear();
        p.render(view);
        self.dirty = true;
        if codes.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        p.task = Some(self.rt.spawn(async move {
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
        self.portfolio.prices.insert(code, result);
        self.portfolio.render(&mut self.expanded.m4.investments);
        self.dirty = true;
    }

    pub(crate) fn open_original_ledger(&mut self) {
        let hwnd = self.window.hwnd();
        if !valid_code(&self.fund_code) {
            return;
        }
        match choose(self.window, &["查看原账本".into(), "编辑原记录".into()]) {
            Some(1) => self.prompt_edit_fund_ledger(),
            Some(0) => {}
            _ => return,
        }
        view_text(
            hwnd,
            "原账本",
            &self.expanded.m4.stock_details[1].join("\n"),
        );
    }

    pub(crate) fn open_plan_row(&mut self, index: usize) {
        let v = &self.expanded.m4.investments;
        let hwnd = self.window.hwnd();
        if self.expanded.m4.stock_subtab == 1 {
            let groups = grouped(&self.portfolio.plans);
            if let Some((code, indices)) = groups.iter().nth(index) {
                let code_owned = (*code).to_owned();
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
                        format!("记一笔（加仓 / 卖出 / 定投 {code_owned}）"),
                    ],
                ) {
                    Some(0) => wisland_win32::view_text_until(
                        hwnd,
                        &format!("{} · 持仓分析", title(&code_owned, h)),
                        &body,
                        self.portfolio.visible_until,
                    ),
                    Some(1) => self.add_plan_for_code(code_owned),
                    _ => {}
                }
            }
            return;
        }
        let Some(plan) = self.portfolio.plans.get(index).cloned() else {
            return;
        };
        match choose(
            self.window,
            &[
                "查看持仓分析".into(),
                "记一笔加仓 / 卖出".into(),
                "修改此记录".into(),
                "删除此记录".into(),
            ],
        ) {
            Some(0) => wisland_win32::view_text_until(
                hwnd,
                "持仓分析",
                &details(
                    &plan,
                    self.portfolio
                        .prices
                        .get(&plan.code)
                        .and_then(Option::as_ref),
                    v.revealed,
                ),
                self.portfolio.visible_until,
            ),
            Some(1) => self.add_plan_for_code(plan.code),
            Some(2) => self.edit_plan(Some(index)),
            Some(3)
                if confirm_choice(
                    hwnd,
                    "删除记录",
                    &format!(
                        "确定删除 {}（{} · {}）？",
                        plan.code,
                        plan.cycle.label(),
                        plan.start
                    ),
                ) =>
            {
                let mut next = self.portfolio.plans.clone();
                next.remove(index);
                self.commit_plans(next, None);
            }
            _ => {}
        }
    }

    fn sync_stock_watchlist(&mut self, code: &str) {
        if valid_code(code) {
            return;
        }
        let mut list = extract_string_list(&self.config, "stocks.watchlist");
        if list.iter().any(|c| c.eq_ignore_ascii_case(code)) {
            return;
        }
        list.push(code.to_owned());
        self.config.set("stocks.watchlist", serde_json::json!(list));
        if let Err(error) = self.config.save(&self.config_path) {
            warn!(%error, "could not sync stock plan to watchlist");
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

    fn commit_plans(&mut self, next: Vec<Plan>, added_code: Option<&str>) -> bool {
        match self.portfolio.save(next) {
            Ok(()) => {
                if let Some(code) = added_code {
                    self.sync_stock_watchlist(code);
                }
                self.expanded.m4.investments.lookup = false;
                self.refresh_investments();
                true
            }
            Err(e) => {
                self.expanded.m4.investments.status = e;
                false
            }
        }
    }

    fn add_plan_for_code(&mut self, code: String) {
        if self.portfolio.error.is_some() {
            return;
        }
        let choices = Cycle::ALL.map(|c| c.label().to_owned());
        let Some(pick) = choose(self.window, &choices) else {
            return;
        };
        let cycle = Cycle::ALL[pick];
        let Some(plan) = self.prompt_plan_fields(code, cycle, None) else {
            return;
        };
        let mut next = self.portfolio.plans.clone();
        next.push(plan.clone());
        if let Err(msg) = plans::validate_list(&next) {
            self.expanded.m4.investments.status = msg.into();
            return;
        }
        self.commit_plans(next, Some(&plan.code));
    }

    pub(crate) fn edit_plan(&mut self, index: Option<usize>) {
        if self.portfolio.error.is_some() {
            return;
        }
        let old = index.and_then(|i| self.portfolio.plans.get(i));
        let Some(plan) = self.ask_plan(old) else {
            return;
        };
        let mut next = self.portfolio.plans.clone();
        let i = index.unwrap_or(next.len());
        if i < next.len() {
            next[i] = plan.clone();
        } else {
            next.push(plan.clone());
        }
        if let Err(msg) = plans::validate_list(&next) {
            self.expanded.m4.investments.status = msg.into();
            return;
        }
        if self.commit_plans(next, Some(&plan.code)) {
            let m = &mut self.expanded.m4;
            m.investments.page[1] = i / 4;
            m.investments.page[0] = grouped(&self.portfolio.plans)
                .keys()
                .position(|c| *c == plan.code)
                .unwrap_or(0)
                / 4;
        }
    }

    fn ask_plan(&self, old: Option<&Plan>) -> Option<Plan> {
        let hwnd = self.window.hwnd();
        let m = &self.expanded.m4;
        let (code, cycle) = if let Some(p) = old {
            (p.code.clone(), p.cycle)
        } else {
            let mut codes = Vec::new();
            let mut labels = vec!["输入基金或股票代码…".into()];
            if let Some(f) = &self.fund_quote {
                codes.push(f.code.clone());
                labels.push(format!("{} · {}", f.code, f.name));
            }
            for s in &m.stocks {
                codes.push(s.code.clone());
                labels.push(format!("{} · {}", s.code, s.name));
            }
            let choice = choose(self.window, &labels)?;
            let code = if choice == 0 {
                let mut input = String::new();
                loop {
                    input = prompt_text(
                        hwnd,
                        "输入基金代码（如 006479）或股票代码（如 sh600519 / hk00700 / usNVDA）",
                        &input,
                        false,
                    )?;
                    if let Some(code) = plans::symbol(&input) {
                        break code;
                    }
                    view_text(
                        hwnd,
                        "代码格式有误",
                        "场外基金填 6 位代码；股票请加 sh / sz / bj / hk / us 前缀。",
                    );
                }
            } else {
                codes.get(choice - 1)?.clone()
            };
            let choices = Cycle::ALL.map(|c| c.label().to_owned());
            let cycle = Cycle::ALL[choose(self.window, &choices)?];
            (code, cycle)
        };
        self.prompt_plan_fields(code, cycle, old)
    }

    fn prompt_plan_fields(&self, code: String, cycle: Cycle, old: Option<&Plan>) -> Option<Plan> {
        let hwnd = self.window.hwnd();
        let confirmed = cycle == Cycle::Confirmed;
        let is_sell = cycle == Cycle::Sell;
        let currency = if code.starts_with("us") {
            "美元"
        } else if code.starts_with("hk") {
            "港元"
        } else {
            "元"
        };
        let mut amount = old.map(|p| decimal(p.cents, 2)).unwrap_or_default();
        let mut start = old
            .map(|p| p.start)
            .unwrap_or_else(|| Local::now().date_naive())
            .to_string();
        let mut extra = old
            .map(|p| {
                p.units
                    .map(|u| decimal(u, 6))
                    .unwrap_or_else(|| {
                        if confirmed {
                            String::new()
                        } else {
                            decimal(p.fee_ppm, 4)
                        }
                    })
            })
            .unwrap_or_else(|| if confirmed { String::new() } else { "0".into() });
        let mut end = old
            .and_then(|p| p.end)
            .map(|d| d.to_string())
            .unwrap_or_default();
        let label = match cycle {
            Cycle::Confirmed => "持仓总成本",
            Cycle::Sell => "卖出金额",
            Cycle::Once => "买入金额",
            _ => "每期定投金额",
        };
        loop {
            let caption = format!("{code} · {}", cycle.label());
            let hint = if confirmed {
                "已有持仓一键导入：填当前总成本和核对日，份额可留空（按当日净值换算）。"
            } else if is_sell {
                "记录卖出/减仓金额，会自动扣减对应持仓份额。"
            } else {
                "按交易日净值/收盘价自动计算真实持仓盈亏，股票自动加入自选。"
            };
            let money_label = format!("{label}（{currency}）");
            let mut fields = vec![
                (money_label.as_str(), amount.as_str()),
                (
                    if confirmed {
                        "核对日 YYYY-MM-DD"
                    } else if is_sell {
                        "卖出日 YYYY-MM-DD"
                    } else {
                        "起始日 YYYY-MM-DD"
                    },
                    start.as_str(),
                ),
                (
                    if confirmed {
                        "持有份额/股数（可留空）"
                    } else {
                        "费率 %（默认 0）"
                    },
                    extra.as_str(),
                ),
            ];
            if matches!(cycle, Cycle::Daily | Cycle::Weekly | Cycle::Monthly) {
                fields.push(("截止日（可留空）", end.as_str()));
            }
            let values = wisland_win32::prompt_fields(hwnd, &caption, hint, &fields)?;
            amount = values[0].clone();
            start = values[1].clone();
            extra = values[2].clone();
            end = values.get(3).cloned().unwrap_or_default();
            if let Some(plan) =
                Plan::from_fields(code.clone(), cycle, &amount, &start, &extra, &end)
                && (!confirmed || plan.start <= Local::now().date_naive())
            {
                return Some(plan);
            }
            if !confirm_choice(
                hwnd,
                "请核对输入",
                "金额需为正数（最多两位小数），日期格式 YYYY-MM-DD，份额最多六位小数。重新编辑？",
            ) {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let future = Plan::from_fields(
            "000001".into(),
            Cycle::Weekly,
            "50",
            "2026-03-01",
            "0",
            "",
        )
        .unwrap();
        let mut p = Portfolio::default();
        p.plans = vec![actual, future];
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
        let sell = Plan::from_fields(
            "000001".into(),
            Cycle::Sell,
            "550",
            "2026-02-02",
            "0",
            "",
        )
        .unwrap();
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
        let mut p = Portfolio::default();
        p.plans = vec![imported, sell];
        p.prices.insert("000001".into(), Some(h));
        p.visible_until = Some(Instant::now() + Duration::from_secs(30));
        let mut v = Investments::default();
        p.render(&mut v);
        assert_eq!(v.watch.len(), 1);
        // Imported 1000 @ 1.00 = 1000 units; sold 550 @ 1.10 = 500 units -> 500 units left = 550 value, net paid = 450, profit = +100
        assert_eq!(v.watch[0].amount, "¥550.00");
        assert_eq!(v.watch[0].detail, "¥+100.00");
        assert_eq!(v.summary.total_value, "¥550.00");
        assert_eq!(v.summary.today_profit, "+50.00");
    }
}
