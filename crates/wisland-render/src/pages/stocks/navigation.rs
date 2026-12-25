//! Keep the numeric layout/action API at the boundary. All routing and captions
//! use the same tab and market order.
use super::M4PagesData;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StockTab {
    Watchlist,
    Portfolio,
    Simulation,
    Research,
}

impl StockTab {
    pub const ALL: [Self; 4] = [
        Self::Watchlist,
        Self::Portfolio,
        Self::Simulation,
        Self::Research,
    ];

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub(super) fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Watchlist => ("自选盯盘", "+ 添加"),
            Self::Portfolio => ("持仓账本", "配置策略"),
            Self::Simulation => ("模拟交易", "运行模拟"),
            Self::Research => ("个股研究", "生成研报"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StockMarket {
    #[default]
    Mainland,
    HongKong,
    US,
    Fund,
}

impl StockMarket {
    pub const EXCHANGES: [Self; 3] = [Self::Mainland, Self::HongKong, Self::US];
    pub const ALL: [Self; 4] = [Self::Mainland, Self::HongKong, Self::US, Self::Fund];

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|market| market.key() == key)
            .unwrap_or_default()
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Mainland => "a",
            Self::HongKong => "hk",
            Self::US => "us",
            Self::Fund => "fund",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mainland => "A股",
            Self::HongKong => "港股",
            Self::US => "美股",
            Self::Fund => "基金",
        }
    }
}

pub fn stock_market_key(idx: usize) -> &'static str {
    StockMarket::ALL.get(idx).copied().unwrap_or_default().key()
}

impl M4PagesData {
    pub fn stock_tab(&self) -> Option<StockTab> {
        StockTab::from_index(self.stock_subtab)
    }

    pub fn market(&self) -> StockMarket {
        StockMarket::ALL
            .get(self.stock_market)
            .copied()
            .unwrap_or_default()
    }

    pub fn clear_stock_selection(&mut self) {
        self.stock_selected = None;
        self.stock_minute_points.clear();
        self.stock_minute_loading = false;
    }

    pub fn select_market(&mut self, index: usize) {
        self.stock_market = index;
        self.watchlist_scroll = 0.0;
        self.clear_stock_selection();
        self.stock_status.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::stocks::{StocksAction, StocksLayout};
    use wisland_core::shape::RectF;

    #[test]
    fn watchlist_scroll_and_click_follow_visible_rows_and_detail_height() {
        use crate::{ExpandedRenderState, PageKey, StockRowView, layout_expanded_hit_zones};

        let mut page = ExpandedRenderState {
            active_tab: PageKey::Stocks,
            nav_progress: 1.0,
            ..Default::default()
        };
        page.m4.stocks = (1..=10)
            .map(|n| StockRowView {
                code: format!("mock{n}"),
                market: "a".into(),
                name: format!("Test {n}"),
                sym: String::new(),
                price: String::new(),
                prev_close: 0.,
                pct_text: String::new(),
                is_up: false,
            })
            .collect();
        let body = RectF {
            x: 10.,
            y: 5.,
            w: 640.,
            h: 396.,
        };
        let layout = |page: &ExpandedRenderState| layout_expanded_hit_zones(body, page);
        let zones = layout(&page);
        let list = zones.stocks_layout.as_ref().unwrap();
        assert_eq!(list.stock_rows.len(), 7);
        let cursor = list.stock_rows[0].1.center();
        assert!(!list.scroll_watchlist(&mut page.m4, cursor, 1.));
        assert!(!list.scroll_watchlist(&mut page.m4, list.subtabs[0].center(), -1.));
        assert!(list.scroll_watchlist(&mut page.m4, cursor, -20.));

        let zones = layout(&page);
        let list = zones.stocks_layout.as_ref().unwrap();
        assert_eq!(zones.hit_stock_row(cursor), Some("mock4"));
        assert!(!list.scroll_watchlist(&mut page.m4, cursor, -1.));
        let last = list.stock_rows.last().unwrap().1.center();
        let Some(StocksAction::SelectStock(code)) = zones.hit_stocks(last) else {
            panic!("last visible row must be clickable");
        };
        assert_eq!(code, "mock10");
        list.reveal_stock(&mut page.m4, &code);
        page.m4.stock_selected = Some(code);

        let zones = layout(&page);
        let list = zones.stocks_layout.as_ref().unwrap();
        assert_eq!(list.stock_rows.len(), 4);
        assert_eq!(list.detail_code.as_deref(), Some("mock10"));
        assert_eq!(zones.hit_stock_row(cursor), None);
        assert!(!list.scroll_watchlist(&mut page.m4, cursor, 1.));
        for (i, (_, rect)) in list.stock_rows.iter().enumerate() {
            assert!(rect.y + rect.h <= body.y + body.h);
            assert_eq!(
                zones.hit_stocks(rect.center()),
                Some(StocksAction::SelectStock(format!("mock{}", i + 7)))
            );
        }
        let cursor = list.stock_rows[0].1.center();
        assert!(list.scroll_watchlist(&mut page.m4, cursor, 20.));
        let list = layout(&page).stocks_layout.unwrap();
        assert_eq!(list.hit_stock_row(cursor), Some("mock1"));
        assert!(list.scroll_watchlist(&mut page.m4, cursor, -20.));
        page.m4.clear_stock_selection();
        let list = layout(&page).stocks_layout.unwrap();
        assert_eq!(list.stock_rows.len(), 7);
        assert_eq!(list.hit_stock_row(last), Some("mock10"));
        assert!(list.scroll_watchlist(&mut page.m4, last, 1.));
        assert_eq!(page.m4.watchlist_scroll, 2.);

        page.m4.stocks[9].market = "hk".into();
        page.m4.select_market(StockMarket::HongKong as usize);
        let list = layout(&page).stocks_layout.unwrap();
        assert_eq!(page.m4.watchlist_scroll, 0.);
        assert_eq!(list.stock_rows.len(), 1);
        assert_eq!(list.stock_rows[0].0, "mock10");
        page.m4.select_market(StockMarket::Mainland as usize);
        assert_eq!(
            layout(&page).stocks_layout.unwrap().stock_rows[0].0,
            "mock1"
        );
    }

    #[test]
    fn action_and_hit_targets_follow_the_visible_tab_order() {
        let mut data = M4PagesData::default();
        let r = RectF {
            x: 0.,
            y: 0.,
            w: 512.,
            h: 330.,
        };
        for (index, tab) in StockTab::ALL.into_iter().enumerate() {
            data.stock_subtab = index;
            assert_eq!(index, tab as usize);
            assert_eq!(data.stock_tab(), Some(tab));
            let layout = StocksLayout::new(r, &data);
            assert_eq!(layout.action_btn.unwrap().1, tab.labels().1);
            assert_eq!(
                layout.hit(layout.subtabs[index].center()),
                Some(StocksAction::Subtab(index))
            );
            assert_eq!(layout.market_tabs.is_some(), tab == StockTab::Watchlist);
        }
        assert_eq!(StockTab::from_index(usize::MAX), None);
    }

    #[test]
    fn market_keys_roundtrip_and_switches_clear_the_previous_chart() {
        let mut data = M4PagesData::default();
        for (index, market) in StockMarket::ALL.into_iter().enumerate() {
            assert_eq!(index, market as usize);
            assert_eq!(StockMarket::from_key(stock_market_key(index)), market);
            data.stock_selected = Some("old".into());
            data.stock_minute_points.push(1.0);
            data.stock_minute_loading = true;
            data.stock_status = "old".into();
            data.select_market(index);
            assert_eq!(data.market(), market);
            assert!(data.stock_selected.is_none() && data.stock_minute_points.is_empty());
            assert!(!data.stock_minute_loading && data.stock_status.is_empty());
        }
        assert_eq!(stock_market_key(usize::MAX), "a");
    }
}
