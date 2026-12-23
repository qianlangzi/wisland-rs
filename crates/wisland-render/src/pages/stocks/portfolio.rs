use super::*;

#[derive(Clone, Debug, Default)]
pub struct PortfolioSummary {
    pub total_value: String,
    pub total_profit: String,
    pub total_pct: String,
    pub total_positive: Option<bool>,
    pub today_profit: String,
    pub today_pct: String,
    pub today_positive: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct Investments {
    pub summary: PortfolioSummary,
    pub watch: Vec<InvestmentRow>,
    pub page: usize,
    pub revealed: bool,
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct InvestmentRow {
    pub title: String,
    pub subtitle: String,
    pub amount: String,
    pub metric: String,
    pub detail: String,
    pub positive: Option<bool>,
}

impl Investments {
    const PAGE_SIZE: usize = 4;

    fn pages(&self) -> usize {
        self.watch.len().div_ceil(Self::PAGE_SIZE).max(1)
    }

    pub fn replace_rows(&mut self, rows: Vec<InvestmentRow>) {
        self.watch = rows;
        self.page = self.page.min(self.pages() - 1);
    }

    pub fn turn(&mut self, next: bool) {
        let last = self.pages() - 1;
        self.page = if next {
            self.page.saturating_add(1).min(last)
        } else {
            self.page.saturating_sub(1)
        };
    }
}

fn hero_card_rect(r: RectF) -> RectF {
    RectF {
        x: r.x,
        y: r.y + 36.0,
        w: r.w,
        h: 72.0,
    }
}

fn eye_btn_rect(r: RectF) -> RectF {
    let hero = hero_card_rect(r);
    RectF {
        x: hero.x + 56.0,
        y: hero.y + 8.0,
        w: 24.0,
        h: 20.0,
    }
}

fn list_card_rect(r: RectF, has_footer: bool) -> RectF {
    let top = r.y + 116.0;
    let bottom_pad = if has_footer { 30.0 } else { 0.0 };
    RectF {
        x: r.x,
        y: top,
        w: r.w,
        h: (r.y + r.h - top - bottom_pad).max(88.0),
    }
}

pub(super) fn layout(r: RectF, m: &M4PagesData) -> Vec<(StocksAction, RectF)> {
    if m.stock_tab() != Some(StockTab::Portfolio) {
        return vec![];
    }
    let v = &m.investments;
    let rows = &v.watch;
    let page = v.page;
    let has_paging = v.pages() > 1;
    let has_footer = has_paging || !v.status.is_empty();
    let mut buttons = vec![(StocksAction::Reveal, eye_btn_rect(r))];

    let card = list_card_rect(r, has_footer);
    let inner_h = (card.h - 10.0).max(120.0);
    let row_h = (inner_h / Investments::PAGE_SIZE as f32).clamp(38.0, 52.0);
    for i in 0..Investments::PAGE_SIZE {
        let index = page * Investments::PAGE_SIZE + i;
        if index < rows.len() {
            buttons.push((
                StocksAction::PlanRow(index),
                RectF {
                    x: card.x + 6.0,
                    y: card.y + 5.0 + row_h * i as f32,
                    w: card.w - 12.0,
                    h: row_h,
                },
            ));
        }
    }
    if page > 0 {
        buttons.push((
            StocksAction::PlanPage(false),
            RectF {
                x: r.x + r.w - 118.0,
                y: r.y + r.h - 24.0,
                w: 54.0,
                h: 22.0,
            },
        ));
    }
    if page + 1 < v.pages() {
        buttons.push((
            StocksAction::PlanPage(true),
            RectF {
                x: r.x + r.w - 56.0,
                y: r.y + r.h - 24.0,
                w: 54.0,
                h: 22.0,
            },
        ));
    }
    buttons
}

fn draw_eye_icon(
    ctx: &ID2D1DeviceContext,
    rect: RectF,
    revealed: bool,
    color: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    let Ok(brush) = (unsafe { ctx.CreateSolidColorBrush(&color, None) }) else {
        return;
    };
    unsafe {
        ctx.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: 6.2,
                radiusY: 3.7,
            },
            &brush,
            1.25,
            None,
        );
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: 1.9,
                radiusY: 1.9,
            },
            &brush,
        );
        if !revealed {
            ctx.DrawLine(
                D2D_POINT_2F {
                    x: cx - 5.5,
                    y: cy + 4.8,
                },
                D2D_POINT_2F {
                    x: cx + 5.5,
                    y: cy - 4.8,
                },
                &brush,
                1.4,
                None,
            );
        }
    }
}

pub(super) fn paint(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    r: RectF,
    p: &Palette,
    state: &ExpandedRenderState,
    layout: &StocksLayout,
    alpha: f32,
) {
    let m = &state.m4;
    let v = &m.investments;
    let rows = &v.watch;
    let primary = d2d_color(p.text, alpha);
    let secondary = d2d_color(p.text, p.t2 * alpha);
    let muted = d2d_color(p.text, p.t3 * alpha);
    let s = &v.summary;

    // 1. Portfolio Analysis Hero Card (Total Value + Eye Icon | Total Return | Today P&L)
    let hero = hero_card_rect(r);
    fill_rr(ctx, hero, 16.0, d2d_color(p.card, 0.80 * alpha));
    stroke_rr(ctx, hero, 16.0, d2d_color(p.text, 0.09 * alpha), 1.0);

    let col1_w = hero.w * 0.40;
    let col2_w = hero.w * 0.32;
    let col3_w = hero.w - col1_w - col2_w;

    // Col 1: 总持仓 + Eye Icon
    draw_txt(
        ctx,
        &formats.label_sm,
        "总持仓",
        RectF {
            x: hero.x + 14.0,
            y: hero.y + 9.0,
            w: 44.0,
            h: 18.0,
        },
        muted,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let eye_r = eye_btn_rect(r);
    let eye_hov = is_hovered(state, eye_r);
    if eye_hov {
        fill_rr(ctx, eye_r, 8.0, d2d_color(p.hover, 0.85 * alpha));
    }
    draw_eye_icon(
        ctx,
        eye_r,
        v.revealed,
        if eye_hov { primary } else { secondary },
    );

    let total_val_text = if s.total_value.is_empty() {
        if v.revealed { "0.00" } else { "****" }
    } else {
        s.total_value.as_str()
    };
    draw_txt(
        ctx,
        &formats.title_sm,
        total_val_text,
        RectF {
            x: hero.x + 14.0,
            y: hero.y + 32.0,
            w: col1_w - 20.0,
            h: 28.0,
        },
        primary,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Subtle vertical dividers between summary columns
    let vdiv_col = d2d_color(p.text, 0.07 * alpha);
    if let Ok(vdiv) = unsafe { ctx.CreateSolidColorBrush(&vdiv_col, None) } {
        for dx in [col1_w, col1_w + col2_w] {
            unsafe {
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: hero.x + dx,
                        y: hero.y + 16.0,
                    },
                    D2D_POINT_2F {
                        x: hero.x + dx,
                        y: hero.y + hero.h - 16.0,
                    },
                    &vdiv,
                    1.0,
                    None,
                );
            }
        }
    }

    // Col 2: 持有收益 + Return % badge
    let c2x = hero.x + col1_w + 14.0;
    draw_txt(
        ctx,
        &formats.label_sm,
        "持有收益",
        RectF {
            x: c2x,
            y: hero.y + 9.0,
            w: 52.0,
            h: 18.0,
        },
        muted,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let total_col = match s.total_positive {
        Some(true) => d2d_color(p.up, alpha),
        Some(false) => d2d_color(p.down, alpha),
        None => secondary,
    };
    if !s.total_pct.is_empty() {
        let pct_r = RectF {
            x: c2x + 54.0,
            y: hero.y + 9.0,
            w: (col2_w - 72.0).max(52.0),
            h: 18.0,
        };
        let pill_bg = match s.total_positive {
            Some(true) => d2d_color(p.up, 0.14 * alpha),
            Some(false) => d2d_color(p.down, 0.14 * alpha),
            None => d2d_color(p.track, 0.7 * alpha),
        };
        fill_rr(ctx, pct_r, 9.0, pill_bg);
        draw_txt(
            ctx,
            &formats.label_sm,
            &s.total_pct,
            pct_r,
            total_col,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    let total_profit_text = if s.total_profit.is_empty() {
        if v.revealed { "--" } else { "****" }
    } else {
        s.total_profit.as_str()
    };
    draw_txt(
        ctx,
        &formats.body_medium,
        total_profit_text,
        RectF {
            x: c2x,
            y: hero.y + 34.0,
            w: col2_w - 22.0,
            h: 24.0,
        },
        if v.revealed { total_col } else { secondary },
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Col 3: 单日估算 + Today %
    let c3x = hero.x + col1_w + col2_w + 14.0;
    let today_col = match s.today_positive {
        Some(true) => d2d_color(p.up, alpha),
        Some(false) => d2d_color(p.down, alpha),
        None => secondary,
    };
    draw_txt(
        ctx,
        &formats.label_sm,
        "单日估算",
        RectF {
            x: c3x,
            y: hero.y + 9.0,
            w: 52.0,
            h: 18.0,
        },
        muted,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    if !s.today_pct.is_empty() {
        draw_txt(
            ctx,
            &formats.label_sm,
            &s.today_pct,
            RectF {
                x: c3x + 52.0,
                y: hero.y + 9.0,
                w: (col3_w - 64.0).max(42.0),
                h: 18.0,
            },
            today_col,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
    }
    let today_profit_text = if s.today_profit.is_empty() {
        if v.revealed { "--" } else { "****" }
    } else {
        s.today_profit.as_str()
    };
    draw_txt(
        ctx,
        &formats.body_medium,
        today_profit_text,
        RectF {
            x: c3x,
            y: hero.y + 34.0,
            w: col3_w - 24.0,
            h: 24.0,
        },
        if v.revealed { today_col } else { secondary },
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // 2. Unified Glass Holdings List
    let has_paging = v.pages() > 1;
    let has_footer = has_paging || !v.status.is_empty();
    let card = list_card_rect(r, has_footer);
    fill_rr(ctx, card, 16.0, d2d_color(p.card, 0.68 * alpha));
    stroke_rr(ctx, card, 16.0, d2d_color(p.text, 0.08 * alpha), 1.0);

    if rows.is_empty() {
        let headline = "暂无持仓";
        let hint = "点击右上角「配置策略」一次导入持仓、买卖或定投";
        let cy = card.y + card.h * 0.5;
        draw_txt(
            ctx,
            &formats.body_medium,
            headline,
            RectF {
                x: card.x + 16.0,
                y: cy - 22.0,
                w: card.w - 32.0,
                h: 22.0,
            },
            primary,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            hint,
            RectF {
                x: card.x + 16.0,
                y: cy + 2.0,
                w: card.w - 32.0,
                h: 20.0,
            },
            muted,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let divider_col = d2d_color(p.text, 0.06 * alpha);
    let mut painted_rows = 0usize;
    for (action, b) in &layout.portfolio {
        let hovered = is_hovered(state, *b);
        match action {
            StocksAction::PlanPage(next) => {
                fill_rr(
                    ctx,
                    *b,
                    11.0,
                    d2d_color(
                        if hovered { p.hover } else { p.card },
                        if hovered && state.pointer_down {
                            1.0
                        } else {
                            0.85
                        } * alpha,
                    ),
                );
                stroke_rr(
                    ctx,
                    *b,
                    11.0,
                    d2d_color(p.text, if hovered { 0.22 } else { 0.10 } * alpha),
                    1.0,
                );
                draw_txt(
                    ctx,
                    &formats.label_sm,
                    if *next { "下一页" } else { "上一页" },
                    *b,
                    primary,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
            StocksAction::PlanRow(index) => {
                let row = &rows[*index];
                if painted_rows > 0
                    && let Ok(div_brush) = unsafe { ctx.CreateSolidColorBrush(&divider_col, None) }
                {
                    unsafe {
                        ctx.DrawLine(
                            D2D_POINT_2F {
                                x: b.x + 12.0,
                                y: b.y,
                            },
                            D2D_POINT_2F {
                                x: b.x + b.w - 12.0,
                                y: b.y,
                            },
                            &div_brush,
                            1.0,
                            None,
                        );
                    }
                }
                painted_rows += 1;

                let row_bg = RectF {
                    x: b.x,
                    y: b.y + 2.0,
                    w: b.w,
                    h: (b.h - 4.0).max(24.0),
                };
                if hovered {
                    fill_rr(
                        ctx,
                        row_bg,
                        11.0,
                        d2d_color(
                            p.hover,
                            if state.pointer_down { 0.96 } else { 0.78 } * alpha,
                        ),
                    );
                }

                // Left accent indicator bar
                let accent = match row.positive {
                    Some(true) => d2d_color(p.up, 0.85 * alpha),
                    Some(false) => d2d_color(p.down, 0.85 * alpha),
                    None => d2d_color(p.text, 0.20 * alpha),
                };
                let bar_h = (row_bg.h - 16.0).clamp(16.0, 24.0);
                fill_rr(
                    ctx,
                    RectF {
                        x: row_bg.x + 8.0,
                        y: row_bg.y + (row_bg.h - bar_h) * 0.5,
                        w: 3.0,
                        h: bar_h,
                    },
                    1.5,
                    accent,
                );

                // 3-column mainstream layout: Name/Sub | Holding Amount | Return Pill & Profit
                let right_w = 104.0;
                let mid_w = 96.0;
                let left_x = row_bg.x + 18.0;
                let left_w = (row_bg.w - right_w - mid_w - 30.0).max(90.0);
                let top_h = (row_bg.h * 0.53).max(18.0);
                let bot_h = (row_bg.h - top_h).max(14.0);

                draw_txt(
                    ctx,
                    &formats.body_medium,
                    &row.title,
                    RectF {
                        x: left_x,
                        y: row_bg.y + 3.0,
                        w: left_w,
                        h: top_h - 2.0,
                    },
                    primary,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                draw_txt(
                    ctx,
                    &formats.label_sm,
                    &row.subtitle,
                    RectF {
                        x: left_x,
                        y: row_bg.y + top_h - 1.0,
                        w: left_w,
                        h: bot_h - 2.0,
                    },
                    muted,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );

                if !row.amount.is_empty() {
                    draw_txt(
                        ctx,
                        &formats.body_sub,
                        &row.amount,
                        RectF {
                            x: row_bg.x + row_bg.w - right_w - mid_w - 14.0,
                            y: row_bg.y,
                            w: mid_w,
                            h: row_bg.h,
                        },
                        if v.revealed { primary } else { muted },
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    );
                }

                if !row.metric.is_empty() {
                    let est_w =
                        (row.metric.chars().count() as f32 * 7.8 + 16.0).clamp(64.0, right_w);
                    let pill_h = 20.0;
                    let pill_r = RectF {
                        x: row_bg.x + row_bg.w - 10.0 - est_w,
                        y: row_bg.y + ((top_h - pill_h) * 0.5).max(3.0),
                        w: est_w,
                        h: pill_h,
                    };
                    let (pill_bg, pill_border, pill_txt) = match row.positive {
                        Some(true) => (
                            d2d_color(p.up, 0.15 * alpha),
                            d2d_color(p.up, 0.28 * alpha),
                            d2d_color(p.up, alpha),
                        ),
                        Some(false) => (
                            d2d_color(p.down, 0.15 * alpha),
                            d2d_color(p.down, 0.28 * alpha),
                            d2d_color(p.down, alpha),
                        ),
                        None => (
                            d2d_color(p.track, 0.85 * alpha),
                            d2d_color(p.text, 0.09 * alpha),
                            secondary,
                        ),
                    };
                    fill_rr(ctx, pill_r, 10.0, pill_bg);
                    stroke_rr(ctx, pill_r, 10.0, pill_border, 1.0);
                    draw_txt(
                        ctx,
                        &formats.label_sm,
                        &row.metric,
                        pill_r,
                        pill_txt,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    );
                }

                if !row.detail.is_empty() {
                    let detail_col = if v.revealed {
                        match row.positive {
                            Some(true) => d2d_color(p.up, 0.90 * alpha),
                            Some(false) => d2d_color(p.down, 0.90 * alpha),
                            None => secondary,
                        }
                    } else {
                        muted
                    };
                    draw_txt(
                        ctx,
                        &formats.label_sm,
                        &row.detail,
                        RectF {
                            x: row_bg.x + row_bg.w - right_w - 10.0,
                            y: row_bg.y + top_h - 1.0,
                            w: right_w,
                            h: bot_h - 2.0,
                        },
                        detail_col,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    );
                }
            }
            _ => {}
        }
    }

    // 3. Only show bottom status/paging when actually needed (zero noisy disclaimer text)
    if !v.status.is_empty() {
        draw_txt(
            ctx,
            &formats.label_sm,
            &v.status,
            RectF {
                x: r.x + 6.0,
                y: r.y + r.h - 24.0,
                w: (r.w - 134.0).max(120.0),
                h: 22.0,
            },
            secondary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    } else if has_paging {
        let total_pages = v.pages();
        let page = v.page;
        draw_txt(
            ctx,
            &formats.label_sm,
            &format!("{} / {} 页", page + 1, total_pages),
            RectF {
                x: r.x + 6.0,
                y: r.y + r.h - 24.0,
                w: 80.0,
                h: 22.0,
            },
            muted,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn controls_and_paging_match_painted_rows() {
        let mut m = M4PagesData {
            stock_subtab: StockTab::Portfolio as usize,
            ..Default::default()
        };
        let r = RectF {
            x: 0.,
            y: 0.,
            w: 512.,
            h: 330.,
        };
        m.investments.watch = vec![
            InvestmentRow {
                title: String::new(),
                subtitle: String::new(),
                amount: String::new(),
                metric: String::new(),
                detail: String::new(),
                positive: None,
            };
            7
        ];
        let hit = |m: &M4PagesData, x, y| {
            StocksLayout::new(r, m).hit(wisland_core::shape::PointF { x, y })
        };
        assert_eq!(hit(&m, 66., 52.), Some(StocksAction::Reveal));
        assert_eq!(hit(&m, 480., 315.), Some(StocksAction::PlanPage(true)));
        m.investments.turn(true);
        assert_eq!(hit(&m, 40., 130.), Some(StocksAction::PlanRow(4)));
        assert_eq!(hit(&m, 470., 15.), Some(StocksAction::ActionBtn));
        m.investments
            .replace_rows(m.investments.watch[..4].to_vec());
        assert_eq!(m.investments.page, 0);
        assert_eq!(hit(&m, 40., 130.), Some(StocksAction::PlanRow(0)));
        m.investments.replace_rows(Vec::new());
        m.investments.turn(true);
        assert_eq!(m.investments.page, 0);
    }
}
