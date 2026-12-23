use chrono::Local;
use tracing::warn;
use wisland_render::{PageKey, StocksAction, stock_market_key};
use wisland_services::fund_workflows::{simulate, valid_code};
use wisland_services::stocks::{StockService, normalize_stock_code};
use wisland_win32::{prompt_text, view_text};

use crate::config_sync::extract_string_list;
use crate::frame_loop::AppState;
use crate::funds;
use crate::input::select_market;
use crate::workers::{AsyncMsg, query_fund, spawn_stocks, start_research};

impl<'a> AppState<'a> {
    pub(crate) fn handle_stocks_action(&mut self, action: StocksAction) {
        match action {
            StocksAction::Reveal => self.toggle_investment_privacy(),
            StocksAction::PlanPage(next) => {
                let m = &mut self.expanded.m4;
                m.investments.turn(m.stock_subtab, next);
            }
            StocksAction::PlanRow(i) => self.open_plan_row(i),
            StocksAction::PlanTool if self.expanded.m4.stock_subtab == 1 => self.refresh_investments(),
            StocksAction::PlanTool => self.open_original_ledger(),
            StocksAction::Subtab(sub) => {
                self.expanded.m4.stock_subtab = sub;
            }
            StocksAction::Market(m) => {
                select_market(&mut self.expanded.m4, m);
            }
            StocksAction::SelectStock(code) => {
                self.toggle_stock_selection(code);
            }
            StocksAction::DetailClose => {
                self.clear_stock_selection();
            }
            StocksAction::ResearchSection(idx) => {
                self.expanded.m4.research_active_section = idx;
            }
            StocksAction::ResearchOpenFull => {
                if let Some(report) = &self.research_report {
                    view_text(self.window.hwnd(), "个股研究报告", report);
                }
            }
            StocksAction::DetailRemove(code) => {
                self.remove_stock_from_watchlist(code);
            }
            StocksAction::DetailResearch(code) => {
                self.expanded.m4.stock_subtab = 4;
                if !self.expanded.m4.research_running {
                    self.research_report = None;
                    start_research(
                        &self.rt,
                        &self.tx,
                        &self.config,
                        &mut self.expanded.m4,
                        code,
                    );
                }
            }
            StocksAction::ActionBtn => {
                self.handle_stocks_action_button();
            }
        }
        self.dirty = true;
    }

    fn clear_stock_selection(&mut self) {
        self.expanded.m4.stock_selected = None;
        self.expanded.m4.stock_minute_points.clear();
        self.expanded.m4.stock_minute_loading = false;
    }

    fn toggle_stock_selection(&mut self, code: String) {
        if self
            .expanded
            .m4
            .stock_selected
            .as_deref()
            .is_some_and(|sel| sel.eq_ignore_ascii_case(&code))
        {
            self.clear_stock_selection();
            return;
        }

        let sym_hint = self
            .expanded
            .m4
            .stocks
            .iter()
            .find(|s| s.code.eq_ignore_ascii_case(&code))
            .map(|s| s.sym.clone());
        self.expanded.m4.stock_selected = Some(code.clone());
        self.expanded.m4.stock_minute_points.clear();
        self.expanded.m4.stock_minute_loading = true;
        self.minute_request_id += 1;
        let req_id = self.minute_request_id;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let points = match StockService::new() {
                Ok(svc) => svc
                    .fetch_minute(&code, sym_hint.as_deref())
                    .await
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            let _ = tx.send(AsyncMsg::StockMinute(req_id, code, points));
        });
    }

    fn remove_stock_from_watchlist(&mut self, code: String) {
        let mut list = extract_string_list(&self.config, "stocks.watchlist");
        list.retain(|c| !c.eq_ignore_ascii_case(&code));
        self.config.set("stocks.watchlist", serde_json::json!(list));
        if let Err(error) = self.config.save(&self.config_path) {
            warn!(%error, "could not save watchlist");
        }
        self.expanded
            .m4
            .stocks
            .retain(|s| !s.code.eq_ignore_ascii_case(&code));
        self.clear_stock_selection();
        self.expanded.m4.stock_status = format!("已移除 {code}");
        self.stocks_worker.abort();
        self.stocks_worker = spawn_stocks(
            &self.rt,
            &self.config,
            self.expanded.visible_tabs.contains(&PageKey::Stocks),
            &self.stocks_wake,
            &self.tx,
        );
    }

    fn handle_stocks_action_button(&mut self) {
        match self.expanded.m4.stock_subtab {
            0 => self.prompt_add_watchlist_stock(),
            1 if self.expanded.m4.investments.lookup => self.expanded.m4.investments.lookup = false,
            1 => self.prompt_query_fund(),
            2 => self.edit_plan(None),
            3 if valid_code(&self.fund_code) => self.prompt_fund_simulation(),
            3 => {
                self.expanded.m4.stock_details[self.expanded.m4.stock_subtab - 1] =
                    vec!["请先在「基金盯盘」查询基金".into()];
            }
            4 if !self.expanded.m4.research_running => self.prompt_start_research(),
            _ => {}
        }
    }

    fn prompt_add_watchlist_stock(&mut self) {
        let Some(query) = prompt_text(
            self.window.hwnd(),
            "添加自选股（输入代码、名称或拼音，如 600519 / 茅台 / QQQ / 腾讯）",
            "",
            false,
        ) else {
            return;
        };
        let query = query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        if let Some((code, market)) = normalize_stock_code(&query) {
            let _ = self.tx.send(AsyncMsg::StockSearchAdded(Ok((
                code,
                String::new(),
                market.to_owned(),
            ))));
            return;
        }

        self.expanded.m4.stock_status = format!("正在搜索 “{query}”…");
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let outcome = match StockService::new() {
                Ok(svc) => match svc.search(&query).await {
                    Ok(hits) => {
                        if let Some(first) = hits.into_iter().next() {
                            Ok((first.code, first.name, first.market))
                        } else {
                            Err(format!("未找到与“{query}”匹配的股票"))
                        }
                    }
                    Err(_) => Err("股票搜索失败，请稍后重试".into()),
                },
                Err(_) => Err("搜索服务初始化失败".into()),
            };
            let _ = tx.send(AsyncMsg::StockSearchAdded(outcome));
        });
    }

    fn prompt_query_fund(&mut self) {
        let initial = if self.fund_code.is_empty() {
            "纳斯达克100ETF联接"
        } else {
            self.fund_code.as_str()
        };
        let Some(query) = prompt_text(
            self.window.hwnd(),
            "查询场外基金（输入基金名称或六位代码，如 纳斯达克100ETF联接 / 006479）",
            initial,
            false,
        ) else {
            return;
        };
        let query = query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.fund_request_id += 1;
        self.expanded.m4.investments.lookup = true;
        self.expanded.m4.fund_watch.status = format!("正在查询 {query}…");
        self.expanded.m4.stock_details[0] = vec![format!("正在查询 {query}…")];
        query_fund(&self.rt, self.fund_request_id, query, &self.tx);
    }

    pub(crate) fn prompt_edit_fund_ledger(&mut self) {
        let result = funds::read_ledger(&self.ledger_path).and_then(|ledger| {
            let entries = ledger.get(&self.fund_code).map_or(&[][..], Vec::as_slice);
            let caption = format!(
                "{} 定投记录，每行填写 YYYY-MM-DD 金额 份额",
                self.fund_code
            );
            let Some(text) = prompt_text(
                self.window.hwnd(),
                &caption,
                &funds::edit_text(entries),
                true,
            ) else {
                return Ok(ledger);
            };
            funds::replace_entries(&self.ledger_path, &self.fund_code, entries, &text)
        });
        self.expanded.m4.stock_details[1] =
            funds::ledger_lines(result, &self.fund_code, self.fund_quote.as_ref());
    }

    fn prompt_fund_simulation(&mut self) {
        let end = Local::now().date_naive();
        let start = end - chrono::Days::new(365);
        let initial = format!("{start} {end} 10000 0.15");
        let caption = "定投模拟，依次填写起始日期 结束日期 总预算 申购费率%";
        let Some(text) = prompt_text(self.window.hwnd(), caption, &initial, false) else {
            return;
        };
        self.simulation_request_id += 1;
        match funds::simulation_request(&text) {
            Ok(request) => {
                self.expanded.m4.stock_details[2] = vec!["正在读取历史净值…".into()];
                let tx = self.tx.clone();
                let code = self.fund_code.clone();
                let request_id = self.simulation_request_id;
                self.rt.spawn(async move {
                    let lines = match simulate(&code, request).await {
                        Ok(result) => funds::simulation_lines(&code, result),
                        Err(error) => vec![error],
                    };
                    let _ = tx.send(AsyncMsg::FundSimulation(request_id, code, lines));
                });
            }
            Err(error) => {
                self.expanded.m4.stock_details[2] = vec![error];
            }
        }
    }

    fn prompt_start_research(&mut self) {
        let active_m = stock_market_key(self.expanded.m4.stock_market);
        let default = self
            .expanded
            .m4
            .stock_selected
            .as_deref()
            .or_else(|| {
                self.expanded
                    .m4
                    .stocks
                    .iter()
                    .find(|s| s.market == active_m)
                    .map(|s| s.code.as_str())
            })
            .or_else(|| {
                self.expanded
                    .m4
                    .stocks
                    .first()
                    .map(|s| s.code.as_str())
            })
            .unwrap_or("usQQQ");
        if let Some(code) = prompt_text(
            self.window.hwnd(),
            "输入要研究的股票代码（如 usQQQ / usNVDA / hk00700）",
            default,
            false,
        ) {
            self.research_report = None;
            start_research(
                &self.rt,
                &self.tx,
                &self.config,
                &mut self.expanded.m4,
                code,
            );
        }
    }
}
