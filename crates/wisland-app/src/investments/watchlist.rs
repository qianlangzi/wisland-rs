use super::{Portfolio, title};
use crate::frame_loop::AppState;
use tracing::warn;
use wisland_render::{FundWatchView, StockRowView};
use wisland_services::fund_workflows::valid_code;

impl Portfolio {
    pub(super) fn fund_watchlist_rows(&self, fund_watch: &FundWatchView) -> Vec<StockRowView> {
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
}
