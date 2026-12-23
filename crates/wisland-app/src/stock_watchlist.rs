//! Shared stock watchlist updates for search, plan import and manual removal.
use crate::{
    config_sync::extract_string_list, frame_loop::AppState, stock_alerts, workers::spawn_stocks,
};
use chrono::{DateTime, Utc};
use tracing::warn;
use wisland_core::config::Config;
use wisland_render::{PageKey, pages::stocks::StockMarket};

const KEY: &str = "stocks.watchlist";

pub(crate) fn current(config: &Config) -> Vec<String> {
    extract_string_list(config, KEY)
}

// Preserve the user's order and spelling when matching normalized quote codes.
pub(crate) fn extend<'a>(list: &mut Vec<String>, codes: impl IntoIterator<Item = &'a str>) -> bool {
    let previous = list.len();
    for code in codes {
        if !list.iter().any(|c| c.eq_ignore_ascii_case(code)) {
            list.push(code.to_owned());
        }
    }
    list.len() != previous
}

pub(crate) fn statuses(clock: DateTime<Utc>) -> [String; 3] {
    StockMarket::EXCHANGES.map(|m| {
        format!(
            "{} · {}",
            m.label(),
            stock_alerts::market_status(m.key(), clock)
        )
    })
}

impl AppState<'_> {
    pub(crate) fn save_stock_watchlist(&mut self, list: Vec<String>) {
        self.config.set(KEY, serde_json::json!(list));
        if let Err(error) = self.config.save(&self.config_path) {
            warn!(%error, "could not save watchlist");
        }
        self.restart_stocks();
    }

    pub(crate) fn restart_stocks(&mut self) {
        self.stocks_worker.abort();
        self.stocks_worker = spawn_stocks(
            &self.rt,
            &self.config,
            self.expanded.visible_tabs.contains(&PageKey::Stocks),
            &self.stocks_wake,
            &self.tx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_additions_do_not_trigger_a_save_or_refresh() {
        let mut list = vec!["usAAPL".to_owned()];
        assert!(!extend(&mut list, ["USAapl"]));
        assert!(extend(&mut list, ["hk00700", "hk00700", "sh600000"]));
        assert_eq!(list, ["usAAPL", "hk00700", "sh600000"]);
    }
}
