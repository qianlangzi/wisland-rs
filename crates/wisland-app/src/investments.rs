mod editor;
#[cfg(test)]
mod tests;
mod view;
mod watchlist;

use crate::{
    frame_loop::AppState,
    plans::{self, Plan, grouped},
    settings_input::choose,
    workers::AsyncMsg,
};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};
use wisland_render::pages::stocks::{Investments, StockTab};
use wisland_services::{
    fund_workflows::valid_code,
    investment_prices::{self, History},
};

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

    fn save(&mut self, next: Vec<Plan>) -> Result<(), String> {
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        let path = Path::new(plans::PATH);
        plans::save(path, &self.plans, &next)?;
        self.plans = next;
        Ok(())
    }
}

impl AppState<'_> {
    pub(crate) fn tick_investments(&mut self, active: bool, now: Instant) {
        let m = &mut self.expanded.m4;
        let on_portfolio = active && m.stock_tab() == Some(StockTab::Portfolio);
        let needs_prices = active
            && matches!(
                m.stock_tab(),
                Some(StockTab::Watchlist | StockTab::Portfolio)
            );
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
            .map(|&i| view::details(&self.portfolio.plans[i], h, v.revealed))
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
        let codes = self
            .portfolio
            .plans
            .iter()
            .filter(|plan| !valid_code(&plan.code))
            .map(|plan| plan.code.as_str());
        let mut list = crate::stock_watchlist::current(&self.config);
        if crate::stock_watchlist::extend(&mut list, codes) {
            self.save_stock_watchlist(list);
        }
    }
}
