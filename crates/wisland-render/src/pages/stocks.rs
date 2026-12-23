use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{D2D1_ELLIPSE, ID2D1DeviceContext};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};
use crate::expanded::ExpandedRenderState;

use super::M4PagesData;
mod portfolio;
pub use portfolio::{InvestmentRow, Investments, PortfolioSummary};
use super::primitives::{draw_txt, fill_rr, is_hovered, sliding_rect, stroke_rr};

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
    PlanTool,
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

pub fn stock_market_key(idx: usize) -> &'static str {
    match idx {
        1 => "hk",
        2 => "us",
        _ => "a",
    }
}

#[derive(Clone, Debug)]
pub struct StocksLayout {
    portfolio: Vec<(StocksAction, RectF)>,
    pub subtabs: [RectF; 5],
    pub action_btn: Option<(RectF, &'static str)>,
    pub market_tabs: Option<[RectF; 3]>,
    pub detail_card: Option<RectF>,
    pub detail_code: Option<String>,
    pub detail_research_btn: Option<RectF>,
    pub detail_remove_btn: Option<RectF>,
    pub detail_close_btn: Option<RectF>,
    pub stock_rows: Vec<(String, RectF)>,
    pub research_section_tabs: Vec<(usize, RectF)>,
    pub research_full_btn: Option<RectF>,
}

impl StocksLayout {
    pub fn new(content: RectF, data: &M4PagesData) -> Self {
        let sub_w = 70.0;
        let sub_gap = 4.0;
        let subtabs = std::array::from_fn(|i| RectF {
            x: content.x + i as f32 * (sub_w + sub_gap),
            y: content.y,
            w: sub_w,
            h: 28.0,
        });
        let mut action_btn = stock_action(content, data.stock_subtab);
        if data.stock_subtab == 1 && data.investments.lookup {
            if let Some((_, label)) = &mut action_btn { *label = "返回盯盘"; }
        }
        if data.stock_subtab == 4 {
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
                research_section_tabs,
                research_full_btn,
            };
        }
        if data.stock_subtab != 0 {
            return Self {
                portfolio: portfolio::layout(content,data),
                subtabs,
                action_btn,
                market_tabs: None,
                detail_card: None,
                detail_code: None,
                detail_research_btn: None,
                detail_remove_btn: None,
                detail_close_btn: None,
                stock_rows: Vec::new(),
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
                    h: 88.0,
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
                list_y = card.y + card.h + 8.0;
                (
                    Some(card),
                    Some(research_btn),
                    Some(remove_btn),
                    Some(close_btn),
                )
            } else {
                (None, None, None, None)
            };

        let row_h = 33.0;
        let mut stock_rows = Vec::new();
        let mut y = list_y + 4.0;
        for row in filtered {
            if y + row_h > content.y + content.h - 2.0 {
                break;
            }
            stock_rows.push((
                row.code.clone(),
                RectF {
                    x: content.x,
                    y,
                    w: content.w,
                    h: row_h,
                },
            ));
            y += row_h;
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
            research_section_tabs: Vec::new(),
            research_full_btn: None,
        }
    }

    pub fn hit(&self, pt: wisland_core::shape::PointF) -> Option<StocksAction> {
        let hit = |r: RectF| {
            pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h
        };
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
            if hit(*rect) {return Some(action.clone());}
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
    let tabs = ["自选股", "基金盯盘", "持仓账本", "模拟交易", "个股研究"];
    let first = layout.subtabs[0];
    let last = layout.subtabs[4];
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
    stroke_rr(ctx, active_pill, 14.0, d2d_color(palette.rim1, 0.42 * alpha), 1.0);
    for (i, (lbl, r)) in tabs.iter().zip(layout.subtabs.iter()).enumerate() {
        let active = state.m4.stock_subtab == i;
        let hov = !active && is_hovered(state, *r);
        if hov {
            fill_rr(ctx, *r, 14.0, d2d_color(palette.hover, 0.75 * alpha));
        }
        draw_txt(
            ctx,
            if active { &formats.nav_bold } else { &formats.body_sub },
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
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);
    let pill_fg = d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha);
    let _ = pill_fg;

    if !layout.portfolio.is_empty() {
        portfolio::paint(ctx, formats, content, palette, state, layout, alpha);
        return;
    }
    if state.m4.stock_subtab == 1 {
        paint_fund_watch_tab(ctx, formats, content, palette, state, alpha);
        return;
    }

    if state.m4.stock_subtab == 4 {
        paint_research_tab(ctx, formats, content, palette, state, layout, alpha);
        return;
    }

    if state.m4.stock_subtab > 1 {
        let panel_y = content.y + 36.0;
        let panel_r = RectF {
            x: content.x,
            y: panel_y,
            w: content.w,
            h: (content.h - 36.0).max(96.0),
        };
        fill_rr(ctx, panel_r, 16.0, d2d_color(palette.card, 0.80 * alpha));

        let detail_idx = state.m4.stock_subtab - 1;
        let lines = state
            .m4
            .stock_details
            .get(detail_idx)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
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
        return;
    }

    // Row 2: Compact A股 / 港股 / 美股 filter chips with sliding spring pill + live status dot
    if let Some(mtabs) = layout.market_tabs {
        let mlabels = ["A股", "港股", "美股"];
        let active_m = sliding_rect(&mtabs, state.m4.stock_market_anim);
        fill_rr(ctx, active_m, 12.0, d2d_color(palette.card, 0.94 * alpha));
        stroke_rr(ctx, active_m, 12.0, d2d_color(palette.text, 0.16 * alpha), 1.0);
        for (i, (lbl, r)) in mlabels.iter().zip(mtabs.iter()).enumerate() {
            let active = state.m4.stock_market == i;
            let hov = !active && is_hovered(state, *r);
            if hov {
                fill_rr(ctx, *r, 12.0, d2d_color(palette.hover, 0.72 * alpha));
            }
            draw_txt(
                ctx,
                if active {
                    &formats.body_sub
                } else {
                    &formats.label_sm
                },
                lbl,
                *r,
                if active || hov { text1 } else { text3 },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }

        let status_label = state
            .m4
            .stock_market_status
            .get(state.m4.stock_market)
            .map(String::as_str)
            .unwrap_or("");
        let is_live = status_label.contains("交易中");
        let status_text = if !state.m4.stock_status.is_empty() {
            state.m4.stock_status.as_str()
        } else {
            status_label
        };
        if !status_text.is_empty() {
            let right_x = mtabs[2].x + mtabs[2].w + 12.0;
            let right_w = (content.x + content.w - right_x - 4.0).max(80.0);
            if is_live && state.m4.stock_status.is_empty() {
                if let Ok(dot_brush) =
                    unsafe { ctx.CreateSolidColorBrush(&d2d_color(palette.up, alpha), None) }
                {
                    unsafe {
                        ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: content.x + content.w - 86.0,
                                    y: mtabs[0].y + mtabs[0].h * 0.5,
                                },
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            &dot_brush,
                        );
                    }
                }
            }
            draw_txt(
                ctx,
                &formats.label_sm,
                status_text,
                RectF {
                    x: right_x,
                    y: mtabs[0].y,
                    w: right_w,
                    h: mtabs[0].h,
                },
                if is_live && state.m4.stock_status.is_empty() {
                    text2
                } else {
                    text3
                },
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        }
    }

    // Optional selected stock intraday detail card
    if let (Some(card), Some(sel_code)) = (layout.detail_card, layout.detail_code.as_deref())
        && let Some(row) = state
            .m4
            .stocks
            .iter()
            .find(|s| s.code.eq_ignore_ascii_case(sel_code))
    {
        fill_rr(ctx, card, 16.0, d2d_color(palette.card, 0.88 * alpha));
        let pct_rgba = if row.is_up { palette.up } else { palette.down };
        let title_w = (card.w - 300.0).max(120.0);
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.name,
            RectF {
                x: card.x + 14.0,
                y: card.y + 8.0,
                w: title_w,
                h: 22.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let quote_str = format!("{}  {}", row.price, row.pct_text);
        draw_txt(
            ctx,
            &formats.body_sub,
            &quote_str,
            RectF {
                x: card.x + 14.0 + title_w + 4.0,
                y: card.y + 8.0,
                w: 130.0,
                h: 22.0,
            },
            d2d_color(pct_rgba, alpha),
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        if let Some(btn) = layout.detail_research_btn {
            fill_rr(ctx, btn, 11.0, d2d_color(palette.track, alpha));
            draw_txt(
                ctx,
                &formats.label_sm,
                "个股研究",
                btn,
                text1,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
        if let Some(btn) = layout.detail_remove_btn {
            fill_rr(ctx, btn, 11.0, d2d_color(palette.track, alpha));
            draw_txt(
                ctx,
                &formats.label_sm,
                "删除",
                btn,
                text2,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
        if let Some(btn) = layout.detail_close_btn {
            draw_txt(
                ctx,
                &formats.body_sub,
                "×",
                btn,
                text3,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
        let spark_r = RectF {
            x: card.x + 14.0,
            y: card.y + 36.0,
            w: card.w - 28.0,
            h: 44.0,
        };
        if state.m4.stock_minute_points.len() >= 2 {
            let baseline = (row.prev_close > 0.0).then_some(row.prev_close);
            paint_sparkline(
                ctx,
                spark_r,
                &state.m4.stock_minute_points,
                baseline,
                pct_rgba,
                palette,
                alpha,
            );
        } else {
            let hint = if state.m4.stock_minute_loading {
                "正在加载分时走势…"
            } else {
                "暂无分时走势数据"
            };
            draw_txt(
                ctx,
                &formats.label_sm,
                hint,
                spark_r,
                text3,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }

    // Unified glass container for the stock list
    let list_top = if let Some(card) = layout.detail_card {
        card.y + card.h + 8.0
    } else {
        content.y + 68.0
    };
    let list_box = RectF {
        x: content.x,
        y: list_top,
        w: content.w,
        h: (content.y + content.h - list_top).max(60.0),
    };
    fill_rr(ctx, list_box, 16.0, d2d_color(palette.card, 0.68 * alpha));

    if layout.stock_rows.is_empty() {
        draw_txt(
            ctx,
            &formats.body_sub,
            "该市场暂无自选，点击右上角「+ 添加」搜索股票代码或名称",
            list_box,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    // Filtered StockList rows inside the unified glass card (clean non-overlapping columns + hairlines)
    let divider_col = d2d_color(palette.text, 0.06 * alpha);
    for (idx, (code, row_r)) in layout.stock_rows.iter().enumerate() {
        let Some(row) = state.m4.stocks.iter().find(|s| s.code == *code) else {
            continue;
        };
        if idx > 0
            && let Ok(div_brush) = unsafe { ctx.CreateSolidColorBrush(&divider_col, None) }
        {
            unsafe {
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: row_r.x + 14.0,
                        y: row_r.y,
                    },
                    D2D_POINT_2F {
                        x: row_r.x + row_r.w - 14.0,
                        y: row_r.y,
                    },
                    &div_brush,
                    1.0,
                    None,
                );
            }
        }
        let is_selected = layout
            .detail_code
            .as_deref()
            .is_some_and(|sel| sel.eq_ignore_ascii_case(&row.code));
        let row_hov = !is_selected && is_hovered(state, *row_r);
        if is_selected {
            fill_rr(
                ctx,
                RectF {
                    x: row_r.x + 4.0,
                    y: row_r.y + 2.0,
                    w: row_r.w - 8.0,
                    h: row_r.h - 4.0,
                },
                10.0,
                d2d_color(palette.pill, 0.55 * alpha),
            );
        } else if row_hov {
            fill_rr(
                ctx,
                RectF {
                    x: row_r.x + 4.0,
                    y: row_r.y + 2.0,
                    w: row_r.w - 8.0,
                    h: row_r.h - 4.0,
                },
                10.0,
                d2d_color(palette.hover, if state.pointer_down { 1.0 } else { 0.8 } * alpha),
            );
        }
        // Name (w=184) + Code (x+202, w=88) -> zero overlap even for long ETF names
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.name,
            RectF {
                x: row_r.x + 14.0,
                y: row_r.y,
                w: 184.0,
                h: row_r.h,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            &row.code,
            RectF {
                x: row_r.x + 204.0,
                y: row_r.y,
                w: 96.0,
                h: row_r.h,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.title_sm,
            &row.price,
            RectF {
                x: row_r.x + row_r.w - 196.0,
                y: row_r.y,
                w: 94.0,
                h: row_r.h,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );

        let pct_rgba = if row.is_up { palette.up } else { palette.down };
        let pill_r = RectF {
            x: row_r.x + row_r.w - 92.0,
            y: row_r.y + (row_r.h - 22.0) * 0.5,
            w: 78.0,
            h: 22.0,
        };
        let bg = Rgba::new(pct_rgba.r, pct_rgba.g, pct_rgba.b, 46);
        fill_rr(ctx, pill_r, 11.0, d2d_color(bg, alpha));
        draw_txt(
            ctx,
            &formats.nav_bold,
            &row.pct_text,
            pill_r,
            d2d_color(pct_rgba, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}

fn paint_research_tab(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    layout: &StocksLayout,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);
    let m4 = &state.m4;
    let top_y = content.y + 36.0;
    let full_h = (content.h - 36.0).max(120.0);

    // 1. Running state: live progress bar + stage indicator
    if m4.research_running {
        let card = RectF {
            x: content.x,
            y: top_y,
            w: content.w,
            h: full_h,
        };
        fill_rr(ctx, card, 16.0, d2d_color(palette.card, 0.84 * alpha));
        let heading = if m4.research_symbol.is_empty() {
            "正在启动多智能体研判…".to_owned()
        } else {
            format!("正在研判 {}", m4.research_symbol)
        };
        draw_txt(
            ctx,
            &formats.title_sm,
            &heading,
            RectF {
                x: card.x + 18.0,
                y: card.y + 26.0,
                w: card.w - 96.0,
                h: 26.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let pct_label = format!("{}%", m4.research_progress.min(100));
        draw_txt(
            ctx,
            &formats.title_sm,
            &pct_label,
            RectF {
                x: card.x + card.w - 78.0,
                y: card.y + 26.0,
                w: 60.0,
                h: 26.0,
            },
            d2d_color(palette.up, alpha),
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        let bar_r = RectF {
            x: card.x + 18.0,
            y: card.y + 64.0,
            w: card.w - 36.0,
            h: 8.0,
        };
        fill_rr(ctx, bar_r, 4.0, d2d_color(palette.track, alpha));
        let frac = (m4.research_progress.clamp(4, 100) as f32) / 100.0;
        let fill_r = RectF {
            w: (bar_r.w * frac).max(10.0),
            ..bar_r
        };
        fill_rr(ctx, fill_r, 4.0, d2d_color(palette.up, 0.9 * alpha));
        let stage = if m4.research_stage.is_empty() {
            "正在获取研究数据…".to_owned()
        } else {
            format!("当前阶段 · {}", m4.research_stage)
        };
        draw_txt(
            ctx,
            &formats.body_medium,
            &stage,
            RectF {
                x: card.x + 18.0,
                y: card.y + 88.0,
                w: card.w - 36.0,
                h: 24.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            "可先收起灵动岛继续工作，完成后顶部会弹窗提醒",
            RectF {
                x: card.x + 18.0,
                y: card.y + full_h - 42.0,
                w: card.w - 36.0,
                h: 24.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        return;
    }

    let has_report = !m4.research_summary.is_empty() || !m4.research_sections.is_empty();

    // 2. Error state (no report)
    if !has_report && !m4.research_error.is_empty() {
        let card = RectF {
            x: content.x,
            y: top_y,
            w: content.w,
            h: full_h,
        };
        fill_rr(ctx, card, 16.0, d2d_color(palette.card, 0.82 * alpha));
        let badge = RectF {
            x: card.x + 18.0,
            y: card.y + 22.0,
            w: 76.0,
            h: 22.0,
        };
        let warn_bg = Rgba::new(palette.down.r, palette.down.g, palette.down.b, 46);
        fill_rr(ctx, badge, 11.0, d2d_color(warn_bg, alpha));
        draw_txt(
            ctx,
            &formats.label_sm,
            "研究未完成",
            badge,
            d2d_color(palette.down, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.body_medium,
            &m4.research_error,
            RectF {
                x: card.x + 18.0,
                y: card.y + 56.0,
                w: card.w - 36.0,
                h: 64.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            "提示：可在「设置 → 股票与研究」填写 TradingAgents HTTP 地址与 Token",
            RectF {
                x: card.x + 18.0,
                y: card.y + full_h - 40.0,
                w: card.w - 36.0,
                h: 24.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        return;
    }

    // 3. Empty / Ready state
    if !has_report {
        let card = RectF {
            x: content.x,
            y: top_y,
            w: content.w,
            h: full_h,
        };
        fill_rr(ctx, card, 16.0, d2d_color(palette.card, 0.80 * alpha));
        draw_txt(
            ctx,
            &formats.title_sm,
            "个股行情与研究",
            RectF {
                x: card.x + 20.0,
                y: card.y + 48.0,
                w: card.w - 40.0,
                h: 26.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            "点击右上角「生成研报」输入代码（如 usQQQ / usNVDA），或在自选详情卡点「个股研究」",
            RectF {
                x: card.x + 24.0,
                y: card.y + 84.0,
                w: card.w - 48.0,
                h: 40.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            "默认分析行情和分时走势，可在设置中接入 TradingAgents 获取多智能体研报",
            RectF {
                x: card.x + 24.0,
                y: card.y + 132.0,
                w: card.w - 48.0,
                h: 24.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    // 4. Structured Conclusion Card + Section Detail Card
    let summary_card = RectF {
        x: content.x,
        y: top_y,
        w: content.w,
        h: 112.0,
    };
    fill_rr(ctx, summary_card, 16.0, d2d_color(palette.card, 0.84 * alpha));

    let title_str = if m4.research_date.is_empty() {
        m4.research_symbol.clone()
    } else {
        format!("{}  ·  {}", m4.research_symbol, m4.research_date)
    };
    draw_txt(
        ctx,
        &formats.title_sm,
        &title_str,
        RectF {
            x: summary_card.x + 14.0,
            y: summary_card.y + 9.0,
            w: 220.0,
            h: 24.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    if m4.research_cached {
        let chip = RectF {
            x: summary_card.x + 236.0,
            y: summary_card.y + 11.0,
            w: 44.0,
            h: 20.0,
        };
        fill_rr(ctx, chip, 10.0, d2d_color(palette.track, alpha));
        draw_txt(
            ctx,
            &formats.label_sm,
            "缓存",
            chip,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let rating_label = if !m4.research_rating_cn.is_empty() {
        m4.research_rating_cn.as_str()
    } else if !m4.research_rating.is_empty() {
        m4.research_rating.as_str()
    } else {
        "待复核"
    };
    let rating_col = match m4.research_rating.as_str() {
        "Buy" | "Overweight" => palette.up,
        "Sell" | "Underweight" => palette.down,
        _ => palette.text,
    };
    let rating_r = RectF {
        x: summary_card.x + summary_card.w - 144.0,
        y: summary_card.y + 10.0,
        w: 64.0,
        h: 22.0,
    };
    let rating_bg = Rgba::new(rating_col.r, rating_col.g, rating_col.b, 52);
    fill_rr(ctx, rating_r, 11.0, d2d_color(rating_bg, alpha));
    draw_txt(
        ctx,
        &formats.nav_bold,
        rating_label,
        rating_r,
        d2d_color(rating_col, alpha),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    if let Some(full_btn) = layout.research_full_btn {
        let hov = is_hovered(state, full_btn);
        fill_rr(
            ctx,
            full_btn,
            11.0,
            d2d_color(if hov { palette.hover } else { palette.track }, alpha),
        );
        if hov {
            stroke_rr(ctx, full_btn, 11.0, d2d_color(palette.rim1, 0.45 * alpha), 1.0);
        }
        draw_txt(
            ctx,
            &formats.label_sm,
            "查看全文",
            full_btn,
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let mut by = summary_card.y + 38.0;
    for pt in m4.research_summary.iter().take(2) {
        let line = format!("• {pt}");
        draw_txt(
            ctx,
            &formats.body_sub,
            &line,
            RectF {
                x: summary_card.x + 14.0,
                y: by,
                w: summary_card.w - 28.0,
                h: 21.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        by += 22.0;
    }

    if !m4.research_risk.is_empty() {
        let risk_line = format!("风险提示：{}", m4.research_risk);
        draw_txt(
            ctx,
            &formats.label_sm,
            &risk_line,
            RectF {
                x: summary_card.x + 14.0,
                y: summary_card.y + 84.0,
                w: summary_card.w - 28.0,
                h: 20.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }

    // Bottom Section Switcher & Detail Card
    let sec_y = summary_card.y + summary_card.h + 8.0;
    let sec_h = (content.y + content.h - sec_y).max(68.0);
    let sec_card = RectF {
        x: content.x,
        y: sec_y,
        w: content.w,
        h: sec_h,
    };
    fill_rr(ctx, sec_card, 14.0, d2d_color(palette.card, 0.74 * alpha));

    let active_idx = m4
        .research_active_section
        .min(m4.research_sections.len().saturating_sub(1));
    let sec_rects: Vec<RectF> = layout.research_section_tabs.iter().map(|(_, r)| *r).collect();
    if !sec_rects.is_empty() {
        let sp = sliding_rect(&sec_rects, m4.research_sec_anim);
        fill_rr(ctx, sp, 11.0, d2d_color(palette.pill, alpha));
        stroke_rr(ctx, sp, 11.0, d2d_color(palette.rim1, 0.35 * alpha), 1.0);
    }
    for (i, r) in &layout.research_section_tabs {
        if let Some((title, _)) = m4.research_sections.get(*i) {
            let active = *i == active_idx;
            let hov = !active && is_hovered(state, *r);
            if hov {
                fill_rr(ctx, *r, 11.0, d2d_color(palette.hover, 0.72 * alpha));
            }
            draw_txt(
                ctx,
                &formats.label_sm,
                title,
                *r,
                if active || hov { text1 } else { text3 },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }

    if let Some((_, body)) = m4.research_sections.get(active_idx) {
        draw_txt(
            ctx,
            &formats.body_sub,
            body,
            RectF {
                x: sec_card.x + 14.0,
                y: sec_card.y + 36.0,
                w: sec_card.w - 28.0,
                h: (sec_card.h - 44.0).max(24.0),
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }
}

fn paint_fund_watch_tab(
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
    let fw = &state.m4.fund_watch;
    let card_y = content.y + 36.0;
    let card_r = RectF {
        x: content.x,
        y: card_y,
        w: content.w,
        h: 164.0,
    };
    fill_rr(ctx, card_r, 16.0, d2d_color(palette.card, 0.82 * alpha));

    if fw.code.is_empty() {
        let msg = if !fw.status.is_empty() {
            fw.status.as_str()
        } else {
            "点右上角「查基金」输入名称（如 纳斯达克100ETF联接）或六位代码"
        };
        draw_txt(
            ctx,
            &formats.body_medium,
            msg,
            RectF {
                x: card_r.x + 20.0,
                y: card_r.y,
                w: card_r.w - 40.0,
                h: card_r.h,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    } else {
        draw_txt(
            ctx,
            &formats.title_sm,
            &fw.name,
            RectF {
                x: card_r.x + 16.0,
                y: card_r.y + 12.0,
                w: card_r.w - 190.0,
                h: 24.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let code_chip = RectF {
            x: card_r.x + card_r.w - 166.0,
            y: card_r.y + 14.0,
            w: 64.0,
            h: 20.0,
        };
        fill_rr(ctx, code_chip, 10.0, d2d_color(palette.track, alpha));
        draw_txt(
            ctx,
            &formats.label_sm,
            &fw.code,
            code_chip,
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        if !fw.change_text.is_empty() {
            let pct_rgba = match fw.is_up {
                Some(true) => palette.up,
                Some(false) => palette.down,
                None => palette.text,
            };
            let pill_r = RectF {
                x: card_r.x + card_r.w - 94.0,
                y: card_r.y + 13.0,
                w: 78.0,
                h: 22.0,
            };
            let bg = Rgba::new(pct_rgba.r, pct_rgba.g, pct_rgba.b, 46);
            fill_rr(ctx, pill_r, 11.0, d2d_color(bg, alpha));
            draw_txt(
                ctx,
                &formats.nav_bold,
                &fw.change_text,
                pill_r,
                d2d_color(pct_rgba, alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }

        // KPI row: NAV value + date subtitle
        draw_txt(
            ctx,
            &formats.title_sm,
            &fw.nav_text,
            RectF {
                x: card_r.x + 16.0,
                y: card_r.y + 42.0,
                w: 88.0,
                h: 24.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let meta = if !fw.status.is_empty() {
            fw.status.clone()
        } else {
            format!("单位净值  ·  公布日期 {}", fw.date)
        };
        draw_txt(
            ctx,
            &formats.label_sm,
            &meta,
            RectF {
                x: card_r.x + 104.0,
                y: card_r.y + 44.0,
                w: card_r.w - 120.0,
                h: 20.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        // 20-day NAV sparkline container
        let spark_r = RectF {
            x: card_r.x + 16.0,
            y: card_r.y + 76.0,
            w: card_r.w - 32.0,
            h: 74.0,
        };
        if fw.recent_navs.len() >= 2 {
            let line_col = match fw.is_up {
                Some(false) => palette.down,
                _ => palette.up,
            };
            paint_sparkline(
                ctx,
                spark_r,
                &fw.recent_navs,
                fw.recent_navs.first().copied(),
                line_col,
                palette,
                alpha,
            );
        } else {
            draw_txt(
                ctx,
                &formats.label_sm,
                "近 20 日净值走势加载中…",
                spark_r,
                text3,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }

    // US Nasdaq reference strip (helps off-exchange Nasdaq DCA users gauge overnight move)
    let ref_y = card_r.y + card_r.h + 10.0;
    if ref_y + 48.0 <= content.y + content.h + 2.0 {
        let ref_r = RectF {
            x: content.x,
            y: ref_y,
            w: content.w,
            h: 48.0,
        };
        fill_rr(ctx, ref_r, 14.0, d2d_color(palette.card, 0.72 * alpha));
        let qqq = state
            .m4
            .stocks
            .iter()
            .find(|s| s.code.eq_ignore_ascii_case("usQQQ"))
            .or_else(|| state.m4.stocks.iter().find(|s| s.market == "us"));
        if let Some(q) = qqq {
            let pct_rgba = if q.is_up { palette.up } else { palette.down };
            let tag_r = RectF {
                x: ref_r.x + 14.0,
                y: ref_r.y + 13.0,
                w: 62.0,
                h: 22.0,
            };
            fill_rr(ctx, tag_r, 11.0, d2d_color(palette.track, alpha));
            draw_txt(
                ctx,
                &formats.label_sm,
                "美股参考",
                tag_r,
                text2,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            let left = format!("{} ({})", q.name, q.code);
            draw_txt(
                ctx,
                &formats.body_sub,
                &left,
                RectF {
                    x: tag_r.x + tag_r.w + 10.0,
                    y: ref_r.y + 6.0,
                    w: ref_r.w - 280.0,
                    h: 20.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            draw_txt(
                ctx,
                &formats.label_sm,
                "供支付宝场外纳指 T+1 净值参考",
                RectF {
                    x: tag_r.x + tag_r.w + 10.0,
                    y: ref_r.y + 24.0,
                    w: ref_r.w - 280.0,
                    h: 18.0,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            draw_txt(
                ctx,
                &formats.title_sm,
                &q.price,
                RectF {
                    x: ref_r.x + ref_r.w - 190.0,
                    y: ref_r.y,
                    w: 88.0,
                    h: ref_r.h,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
            let pill_r = RectF {
                x: ref_r.x + ref_r.w - 94.0,
                y: ref_r.y + 13.0,
                w: 78.0,
                h: 22.0,
            };
            let bg = Rgba::new(pct_rgba.r, pct_rgba.g, pct_rgba.b, 46);
            fill_rr(ctx, pill_r, 11.0, d2d_color(bg, alpha));
            draw_txt(
                ctx,
                &formats.nav_bold,
                &q.pct_text,
                pill_r,
                d2d_color(pct_rgba, alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        } else {
            draw_txt(
                ctx,
                &formats.label_sm,
                "提示：在美股自选添加 usQQQ 可在此联动查看纳指昨晚涨跌",
                RectF {
                    x: ref_r.x + 14.0,
                    y: ref_r.y,
                    w: ref_r.w - 28.0,
                    h: ref_r.h,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
    }
}

fn paint_sparkline(
    ctx: &ID2D1DeviceContext,
    rect: RectF,
    points: &[f32],
    baseline: Option<f32>,
    color: Rgba,
    palette: &Palette,
    alpha: f32,
) {
    if points.len() < 2 || rect.w <= 4.0 || rect.h <= 4.0 {
        return;
    }
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    for &v in points {
        if v.is_finite() {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
    }
    if let Some(b) = baseline.filter(|b| b.is_finite()) {
        min_v = min_v.min(b);
        max_v = max_v.max(b);
    }
    if !min_v.is_finite() || !max_v.is_finite() {
        return;
    }
    let span = (max_v - min_v).max(1e-4);
    let pad_y = 3.0;
    let usable_h = (rect.h - pad_y * 2.0).max(2.0);
    let map_y = |v: f32| rect.y + pad_y + (1.0 - ((v - min_v) / span).clamp(0.0, 1.0)) * usable_h;

    if let Some(b) = baseline.filter(|b| b.is_finite())
        && let Ok(base_brush) =
            unsafe { ctx.CreateSolidColorBrush(&d2d_color(palette.text, 0.22 * alpha), None) }
    {
        let by = map_y(b);
        unsafe {
            ctx.DrawLine(
                D2D_POINT_2F { x: rect.x, y: by },
                D2D_POINT_2F {
                    x: rect.x + rect.w,
                    y: by,
                },
                &base_brush,
                1.0,
                None,
            );
        }
    }

    if let Ok(line_brush) = unsafe { ctx.CreateSolidColorBrush(&d2d_color(color, alpha), None) } {
        let step_x = rect.w / (points.len() - 1) as f32;
        let mut prev = D2D_POINT_2F {
            x: rect.x,
            y: map_y(points[0]),
        };
        for (i, &val) in points.iter().enumerate().skip(1) {
            let next = D2D_POINT_2F {
                x: rect.x + i as f32 * step_x,
                y: map_y(val),
            };
            unsafe {
                ctx.DrawLine(prev, next, &line_brush, 1.7, None);
            }
            prev = next;
        }
        unsafe {
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: prev,
                    radiusX: 2.5,
                    radiusY: 2.5,
                },
                &line_brush,
            );
        }
    }
}

pub(crate) fn stock_action(content: RectF, tab: usize) -> Option<(RectF, &'static str)> {
    let label = match tab {
        0 => "+ 添加",
        1 => "查基金",
        2 => "+ 建策略",
        3 => "运行模拟",
        4 => "生成研报",
        _ => return None,
    };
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
