use super::*;

pub(super) fn paint(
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
    // Row 2: Compact A股 / 港股 / 美股 / 基金 filter chips with sliding spring pill + live status dot
    if let Some(mtabs) = layout.market_tabs {
        let mlabels = StockMarket::ALL.map(StockMarket::label);
        let active_m = sliding_rect(&mtabs, state.m4.stock_market_anim);
        fill_rr(ctx, active_m, 12.0, d2d_color(palette.card, 0.94 * alpha));
        stroke_rr(
            ctx,
            active_m,
            12.0,
            d2d_color(palette.text, 0.16 * alpha),
            1.0,
        );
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

        let status_label = if state.m4.market() == StockMarket::Fund {
            "场外基金"
        } else {
            state
                .m4
                .stock_market_status
                .get(state.m4.stock_market)
                .map(String::as_str)
                .unwrap_or("")
        };
        let is_live = status_label.contains("交易中");
        let status_text = if !state.m4.stock_status.is_empty() {
            state.m4.stock_status.as_str()
        } else {
            status_label
        };
        if !status_text.is_empty() {
            let right_x = mtabs[mlabels.len() - 1].x + mtabs[mlabels.len() - 1].w + 12.0;
            let right_w = (content.x + content.w - right_x - 4.0).max(80.0);
            if is_live
                && state.m4.stock_status.is_empty()
                && let Ok(dot_brush) =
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
                if row.market == "fund" {
                    "定投模拟"
                } else {
                    "个股研究"
                },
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
                if row.market == "fund" {
                    "更多"
                } else {
                    "删除"
                },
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
                "正在加载走势…"
            } else if row.market == "fund" {
                "暂无近期净值走势"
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
    let list_box = layout.list_box;
    fill_rr(ctx, list_box, 16.0, d2d_color(palette.card, 0.68 * alpha));

    if layout.stock_rows.is_empty() {
        let empty_hint = if state.m4.market() == StockMarket::Fund {
            "暂无自选基金，点击右上角「+ 添加」或在持仓账本中配置"
        } else {
            "该市场暂无自选，点击右上角「+ 添加」搜索股票代码或名称"
        };
        draw_txt(
            ctx,
            &formats.body_sub,
            empty_hint,
            list_box,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    if layout.max_offset > 0 {
        let visible = layout.stock_rows.len() as f32;
        let height = list_box.h - 12.0;
        let thumb_h = (height * visible / (visible + layout.max_offset as f32)).max(20.0);
        let thumb = RectF {
            x: list_box.x + list_box.w - 8.0,
            y: list_box.y
                + 6.0
                + (height - thumb_h) * layout.first_row as f32 / layout.max_offset as f32,
            w: 4.0,
            h: thumb_h,
        };
        fill_rr(ctx, thumb, 2.0, d2d_color(palette.text, 0.28 * alpha));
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
                d2d_color(
                    palette.hover,
                    if state.pointer_down { 1.0 } else { 0.8 } * alpha,
                ),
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
