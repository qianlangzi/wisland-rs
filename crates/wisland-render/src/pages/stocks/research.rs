use super::*;

pub(super) fn paint_research_tab(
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
    fill_rr(
        ctx,
        summary_card,
        16.0,
        d2d_color(palette.card, 0.84 * alpha),
    );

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
            stroke_rr(
                ctx,
                full_btn,
                11.0,
                d2d_color(palette.rim1, 0.45 * alpha),
                1.0,
            );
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
    let sec_rects: Vec<RectF> = layout
        .research_section_tabs
        .iter()
        .map(|(_, r)| *r)
        .collect();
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
