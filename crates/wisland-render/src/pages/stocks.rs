use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{D2D1_ELLIPSE, ID2D1DeviceContext};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use wisland_core::shape::{PointF, RectF};
use wisland_core::theme::{Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};
use crate::expanded::ExpandedRenderState;

use super::M4PagesData;
mod navigation;
mod portfolio;
mod research;
mod watchlist;
use super::primitives::{draw_txt, fill_rr, is_hovered, sliding_rect, stroke_rr};
pub use navigation::{StockMarket, StockTab, stock_market_key};
pub use portfolio::{InvestmentRow, Investments, PortfolioSummary};
use research::paint_research_tab;

#[derive(Clone, Debug)]
pub struct StockRowView {
    pub code: String,
    pub sym: String,
    pub name: String,
    pub market: String,
    pub price: String,
    pub prev_close: f32,
    pub pct_text: String,
    pub is_up: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FundWatchView {
    pub code: String,
    pub name: String,
    pub date: String,
    pub nav_text: String,
    pub change_text: String,
    pub is_up: Option<bool>,
    pub recent_navs: Vec<f32>,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StocksAction {
    Reveal,
    PlanPage(bool),
    PlanRow(usize),
    Subtab(usize),
    ActionBtn,
    Market(usize),
    SelectStock(String),
    DetailResearch(String),
    DetailRemove(String),
    DetailClose,
    ResearchSection(usize),
    ResearchOpenFull,
}

const ROW_HEIGHT: f32 = 33.0;
const DETAIL_HEIGHT: f32 = 88.0;
const DETAIL_GAP: f32 = 8.0;

fn row_capacity(height: f32) -> usize {
    // Four pixels above the first row and two below the last.
    ((height - 6.0) / ROW_HEIGHT).floor() as usize
}

#[derive(Clone, Debug)]
pub struct StocksLayout {
    portfolio: Vec<(StocksAction, RectF)>,
    pub subtabs: [RectF; StockTab::ALL.len()],
    pub action_btn: Option<(RectF, &'static str)>,
    pub market_tabs: Option<[RectF; StockMarket::ALL.len()]>,
    pub detail_card: Option<RectF>,
    pub detail_code: Option<String>,
    pub detail_research_btn: Option<RectF>,
    pub detail_remove_btn: Option<RectF>,
    pub detail_close_btn: Option<RectF>,
    pub stock_rows: Vec<(String, RectF)>,
    list_box: RectF,
    first_row: usize,
    max_offset: usize,
    pub research_section_tabs: Vec<(usize, RectF)>,
    pub research_full_btn: Option<RectF>,
}

impl StocksLayout {
    pub fn new(content: RectF, data: &M4PagesData) -> Self {
        let sub_w = 82.0;
        let sub_gap = 4.0;
        let subtabs = std::array::from_fn(|i| RectF {
            x: content.x + i as f32 * (sub_w + sub_gap),
            y: content.y,
            w: sub_w,
            h: 28.0,
        });
        let action_btn = stock_action(content, data.stock_subtab);
        if data.stock_tab() == Some(StockTab::Research) {
            let has_report = !data.research_running
                && (!data.research_summary.is_empty() || !data.research_sections.is_empty());
            let mut research_section_tabs = Vec::new();
            let research_full_btn = if has_report {
                let top_card_y = content.y + 36.0;
                let full_btn = RectF {
                    x: content.x + content.w - 72.0,
                    y: top_card_y + 10.0,
                    w: 60.0,
                    h: 22.0,
                };
                let sec_y = top_card_y + 120.0;
                let count = data.research_sections.len().min(5);
                let mut sx = content.x + 12.0;
                for i in 0..count {
                    research_section_tabs.push((
                        i,
                        RectF {
                            x: sx,
                            y: sec_y + 8.0,
                            w: 66.0,
                            h: 22.0,
                        },
                    ));
                    sx += 72.0;
                }
                Some(full_btn)
            } else {
                None
            };
            return Self {
                portfolio: Vec::new(),
                subtabs,
                action_btn,
                market_tabs: None,
                detail_card: None,
                detail_code: None,
                detail_research_btn: None,
                detail_remove_btn: None,
                detail_close_btn: None,
                stock_rows: Vec::new(),
                list_box: RectF::default(),
                first_row: 0,
                max_offset: 0,
                research_section_tabs,
                research_full_btn,
            };
        }
        if data.stock_tab() != Some(StockTab::Watchlist) {
            return Self {
                portfolio: portfolio::layout(content, data),
                subtabs,
                action_btn,
                market_tabs: None,
                detail_card: None,
                detail_code: None,
                detail_research_btn: None,
                detail_remove_btn: None,
                detail_close_btn: None,
                stock_rows: Vec::new(),
                list_box: RectF::default(),
                first_row: 0,
                max_offset: 0,
                research_section_tabs: Vec::new(),
                research_full_btn: None,
            };
        }

        let market_y = content.y + 36.0;
        let seg_w = 56.0;
        let seg_gap = 6.0;
        let market_tabs = Some(std::array::from_fn(|i| RectF {
            x: content.x + i as f32 * (seg_w + seg_gap),
            y: market_y,
            w: seg_w,
            h: 24.0,
        }));

        let active_market = stock_market_key(data.stock_market);
        let filtered: Vec<&StockRowView> = data
            .stocks
            .iter()
            .filter(|s| s.market == active_market)
            .collect();

        let selected = data.stock_selected.as_deref().and_then(|sel| {
            filtered
                .iter()
                .find(|s| s.code.eq_ignore_ascii_case(sel))
                .map(|s| s.code.clone())
        });

        let mut list_y = market_y + 32.0;
        let (detail_card, detail_research_btn, detail_remove_btn, detail_close_btn) =
            if selected.is_some() {
                let card = RectF {
                    x: content.x,
                    y: list_y,
                    w: content.w,
                    h: DETAIL_HEIGHT,
                };
                let close_btn = RectF {
                    x: card.x + card.w - 30.0,
                    y: card.y + 8.0,
                    w: 22.0,
                    h: 22.0,
                };
                let remove_btn = RectF {
                    x: close_btn.x - 46.0,
                    y: card.y + 8.0,
                    w: 42.0,
                    h: 22.0,
                };
                let research_btn = RectF {
                    x: remove_btn.x - 62.0,
                    y: card.y + 8.0,
                    w: 58.0,
                    h: 22.0,
                };
                list_y = card.y + card.h + DETAIL_GAP;
                (
                    Some(card),
                    Some(research_btn),
                    Some(remove_btn),
                    Some(close_btn),
                )
            } else {
                (None, None, None, None)
            };

        let list_box = RectF {
            y: list_y,
            h: (content.y + content.h - list_y).max(0.0),
            ..content
        };
        let capacity = row_capacity(list_box.h);
        let max_offset = filtered.len().saturating_sub(capacity);
        let first_row = (data.watchlist_scroll.round() as usize).min(max_offset);
        let mut stock_rows = Vec::new();
        for (slot, row) in filtered.iter().skip(first_row).take(capacity).enumerate() {
            stock_rows.push((
                row.code.clone(),
                RectF {
                    x: content.x,
                    y: list_y + 4.0 + slot as f32 * ROW_HEIGHT,
                    w: content.w,
                    h: ROW_HEIGHT,
                },
            ));
        }

        Self {
            portfolio: Vec::new(),
            subtabs,
            action_btn,
            market_tabs,
            detail_card,
            detail_code: selected,
            detail_research_btn,
            detail_remove_btn,
            detail_close_btn,
            stock_rows,
            list_box,
            first_row,
            max_offset,
            research_section_tabs: Vec::new(),
            research_full_btn: None,
        }
    }

    pub fn scroll_watchlist(&self, data: &mut M4PagesData, pt: PointF, delta: f32) -> bool {
        if self.stock_rows.is_empty() || !crate::expanded::contains(self.list_box, pt) {
            return false;
        }
        let max = self.max_offset as f32;
        let next = (data.watchlist_scroll.clamp(0.0, max) - delta).clamp(0.0, max);
        data.watchlist_scroll = next;
        next.round() as usize != self.first_row
    }

    pub fn reveal_stock(&self, data: &mut M4PagesData, code: &str) {
        if self.detail_card.is_none()
            && let Some(slot) = self.stock_rows.iter().position(|(id, _)| id == code)
        {
            let capacity = row_capacity(self.list_box.h - DETAIL_HEIGHT - DETAIL_GAP);
            data.watchlist_scroll = (self.first_row + (slot + 1).saturating_sub(capacity)) as f32;
        }
    }

    pub fn hit(&self, pt: wisland_core::shape::PointF) -> Option<StocksAction> {
        let hit = |r: RectF| pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h;
        for (i, r) in self.subtabs.iter().enumerate() {
            if hit(*r) {
                return Some(StocksAction::Subtab(i));
            }
        }
        if let Some((r, _)) = self.action_btn
            && hit(r)
        {
            return Some(StocksAction::ActionBtn);
        }
        if let Some(r) = self.research_full_btn
            && hit(r)
        {
            return Some(StocksAction::ResearchOpenFull);
        }
        for (action, rect) in &self.portfolio {
            if hit(*rect) {
                return Some(action.clone());
            }
        }
        for (i, r) in &self.research_section_tabs {
            if hit(*r) {
                return Some(StocksAction::ResearchSection(*i));
            }
        }
        if let Some(tabs) = self.market_tabs {
            for (i, r) in tabs.iter().enumerate() {
                if hit(*r) {
                    return Some(StocksAction::Market(i));
                }
            }
        }
        if let Some(code) = &self.detail_code {
            if self.detail_close_btn.is_some_and(hit) {
                return Some(StocksAction::DetailClose);
            }
            if self.detail_remove_btn.is_some_and(hit) {
                return Some(StocksAction::DetailRemove(code.clone()));
            }
            if self.detail_research_btn.is_some_and(hit) {
                return Some(StocksAction::DetailResearch(code.clone()));
            }
        }
        for (code, r) in &self.stock_rows {
            if hit(*r) {
                return Some(StocksAction::SelectStock(code.clone()));
            }
        }
        None
    }

    pub fn hit_stock_row(&self, pt: wisland_core::shape::PointF) -> Option<&str> {
        self.stock_rows
            .iter()
            .find(|(_, r)| pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h)
            .map(|(code, _)| code.as_str())
    }
}

/// StocksPage matching `wisland/ui/pages/info.py::StocksPage` & `StockList`,
/// with A/HK/US market tabs, intraday sparkline card, and Nasdaq off-exchange fund watch.
pub fn paint_stocks_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let pill_fg = d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha);
    let layout = StocksLayout::new(content, &state.m4);

    // Row 1: Top mode tabs strip + smooth spring-sliding pill + right primary action button
    let tabs = StockTab::ALL.map(|tab| tab.labels().0);
    let first = layout.subtabs[0];
    let last = layout.subtabs[tabs.len() - 1];
    let track_r = RectF {
        x: first.x,
        y: first.y,
        w: last.x + last.w - first.x,
        h: 28.0,
    };
    fill_rr(ctx, track_r, 14.0, d2d_color(palette.track, alpha));
    let active_pill = crate::expanded::elastic_pill(
        sliding_rect(&layout.subtabs, state.m4.stock_subtab_anim),
        (layout.subtabs[1].x - first.x) * state.m4.stock_subtab_velocity,
    );
    fill_rr(ctx, active_pill, 14.0, d2d_color(palette.pill, alpha));
    stroke_rr(
        ctx,
        active_pill,
        14.0,
        d2d_color(palette.rim1, 0.42 * alpha),
        1.0,
    );
    for (i, (lbl, r)) in tabs.iter().zip(layout.subtabs.iter()).enumerate() {
        let active = state.m4.stock_subtab == i;
        let hov = !active && is_hovered(state, *r);
        if hov {
            fill_rr(ctx, *r, 14.0, d2d_color(palette.hover, 0.75 * alpha));
        }
        draw_txt(
            ctx,
            if active {
                &formats.nav_bold
            } else {
                &formats.body_sub
            },
            lbl,
            *r,
            if active {
                pill_fg
            } else if hov {
                text1
            } else {
                text2
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    if let Some((action_r, label)) = layout.action_btn {
        let hov = is_hovered(state, action_r);
        fill_rr(
            ctx,
            action_r,
            14.0,
            d2d_color(
                if hov { palette.hover } else { palette.card },
                if hov && state.pointer_down { 1.0 } else { 0.95 } * alpha,
            ),
        );
        stroke_rr(
            ctx,
            action_r,
            14.0,
            d2d_color(palette.text, if hov { 0.24 } else { 0.12 } * alpha),
            1.0,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            label,
            action_r,
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let slide = state.m4.stock_subtab_slide.clamp(-1.0, 1.0);
    let body_dx = slide * 22.0;
    let body_alpha = alpha * (1.0 - 0.55 * slide.abs());
    let body_clip = D2D_RECT_F {
        left: content.x,
        top: content.y + 32.0,
        right: content.x + content.w,
        bottom: content.y + content.h,
    };
    unsafe {
        ctx.PushAxisAlignedClip(
            &body_clip,
            windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
        if body_dx.abs() > 0.05 {
            ctx.SetTransform(&Matrix3x2::translation(body_dx, 0.0));
        }
    }
    paint_stocks_body(ctx, formats, content, palette, state, &layout, body_alpha);
    unsafe {
        if body_dx.abs() > 0.05 {
            ctx.SetTransform(&Matrix3x2::identity());
        }
        ctx.PopAxisAlignedClip();
    }
}

fn paint_stocks_body(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    layout: &StocksLayout,
    alpha: f32,
) {
    match state.m4.stock_tab() {
        Some(StockTab::Portfolio) => {
            portfolio::paint(ctx, formats, content, palette, state, layout, alpha)
        }
        Some(StockTab::Research) => {
            paint_research_tab(ctx, formats, content, palette, state, layout, alpha)
        }
        Some(StockTab::Simulation) => {
            paint_simulation(ctx, formats, content, palette, state, alpha)
        }
        Some(StockTab::Watchlist) => {
            watchlist::paint(ctx, formats, content, palette, state, layout, alpha)
        }
        None => {}
    }
}

fn paint_simulation(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);
    let panel_y = content.y + 36.0;
    let panel_r = RectF {
        x: content.x,
        y: panel_y,
        w: content.w,
        h: (content.h - 36.0).max(96.0),
    };
    fill_rr(ctx, panel_r, 16.0, d2d_color(palette.card, 0.80 * alpha));

    let lines = &state.m4.simulation_lines;
    if lines.is_empty() {
        draw_txt(
            ctx,
            &formats.body_medium,
            "暂无数据，请点击右上角按钮操作",
            panel_r,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }
    let mut y = panel_r.y + 10.0;
    let divider_col = d2d_color(palette.text, 0.08 * alpha);
    for (idx, line) in lines.iter().take(7).enumerate() {
        let h = if line.contains('\n') {
            44.0
        } else if idx == 0 {
            30.0
        } else {
            28.0
        };
        if y + h > panel_r.y + panel_r.h - 6.0 {
            break;
        }
        if idx > 0
            && let Ok(div_brush) = unsafe { ctx.CreateSolidColorBrush(&divider_col, None) }
        {
            unsafe {
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: panel_r.x + 14.0,
                        y: y - 2.0,
                    },
                    D2D_POINT_2F {
                        x: panel_r.x + panel_r.w - 14.0,
                        y: y - 2.0,
                    },
                    &div_brush,
                    1.0,
                    None,
                );
            }
        }
        let fmt = if idx == 0 {
            &formats.title_sm
        } else {
            &formats.body_sub
        };
        let col = if idx == 0 { text1 } else { text2 };
        draw_txt(
            ctx,
            fmt,
            line,
            RectF {
                x: panel_r.x + 14.0,
                y,
                w: panel_r.w - 28.0,
                h,
            },
            col,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        y += h + 4.0;
    }
}

pub(crate) fn stock_action(content: RectF, tab: usize) -> Option<(RectF, &'static str)> {
    let label = StockTab::from_index(tab)?.labels().1;
    Some((
        RectF {
            x: content.x + content.w - 84.0,
            y: content.y,
            w: 84.0,
            h: 28.0,
        },
        label,
    ))
}
