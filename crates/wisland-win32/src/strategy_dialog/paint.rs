use super::*;

pub(super) fn paint(hwnd: HWND, state: &FormState<'_>) {
    let pal = DialogPalette::for_theme(state.dark);
    let s = |v| state.layout.s(v);
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        crate::material::paint_popup(
            hdc,
            rc,
            pal.bg,
            if state.glass {
                state.layout.header_h
            } else {
                0
            },
            |hdc| {
                // Footer background + hairline
                let footer = RECT {
                    top: state.layout.save_rect.top - s(14.0),
                    ..rc
                };
                crate::material::fill(hdc, footer, pal.footer);
                crate::material::fill(
                    hdc,
                    RECT {
                        bottom: footer.top + 1,
                        ..footer
                    },
                    pal.border,
                );

                // Header title + subtitle
                let title_r = RECT {
                    left: state.layout.list_card.left,
                    top: s(10.0),
                    right: state.layout.close_rect.left - s(8.0),
                    bottom: s(32.0),
                };
                draw_centered_text(
                    hdc,
                    title_r,
                    "配置投资策略",
                    state.resources.title_font,
                    pal.text,
                    true,
                );
                draw_centered_text(
                    hdc,
                    RECT {
                        top: s(31.0),
                        bottom: state.layout.header_h - s(2.0),
                        ..title_r
                    },
                    "连续添加后统一保存，点击清单行可修改，滚轮可翻阅",
                    state.resources.small_font,
                    pal.text_muted,
                    true,
                );

                // Close button
                if state.hover == Hover::Close {
                    fill_round_rect(hdc, state.layout.close_rect, s(14.0), pal.close_hover, None);
                }
                draw_centered_text(
                    hdc,
                    state.layout.close_rect,
                    "×",
                    state.resources.title_font,
                    if state.hover == Hover::Close {
                        pal.text
                    } else {
                        pal.text_muted
                    },
                    false,
                );

                // Type selector segmented pills
                for (i, r) in state.layout.kind_rects.iter().enumerate() {
                    let active = state.selected_kind == Cycle::ALL[i];
                    let hov = !active && state.hover == Hover::Kind(i);
                    let bg = if active {
                        pal.pill_active
                    } else if hov {
                        pal.btn_secondary_hover
                    } else {
                        pal.pill_bg
                    };
                    let border = if active { None } else { Some(pal.border) };
                    fill_round_rect(hdc, *r, s(8.0), bg, border);
                    draw_centered_text(
                        hdc,
                        *r,
                        kind_label(Cycle::ALL[i]),
                        state.resources.small_font,
                        if active {
                            pal.pill_active_fg
                        } else if hov {
                            pal.text
                        } else {
                            pal.text_muted
                        },
                        false,
                    );
                }

                // Quick-pick code chips
                if !state.layout.chip_rects.is_empty() {
                    let first = state.layout.chip_rects[0];
                    draw_centered_text(
                        hdc,
                        RECT {
                            left: state.layout.list_card.left,
                            top: first.top,
                            right: first.left - s(4.0),
                            bottom: first.bottom,
                        },
                        "快捷填入",
                        state.resources.small_font,
                        pal.text_muted,
                        true,
                    );
                    for (i, r) in state.layout.chip_rects.iter().enumerate() {
                        let hov = state.hover == Hover::Chip(i);
                        fill_round_rect(
                            hdc,
                            *r,
                            s(11.0),
                            if hov {
                                pal.btn_secondary_hover
                            } else {
                                pal.surface_alt
                            },
                            Some(pal.border),
                        );
                        draw_centered_text(
                            hdc,
                            *r,
                            &state.chips[i].0,
                            state.resources.small_font,
                            if hov { pal.text } else { pal.text_muted },
                            false,
                        );
                    }
                }

                // Form labels & rounded input frames
                let labels = match state.selected_kind {
                    Cycle::Confirmed => [
                        "基金 / 股票代码（如 019547 / usNVDA）",
                        "持仓总成本",
                        "核对日（YYYY-MM-DD）",
                        "份额 / 股数（可留空）",
                        "",
                    ],
                    Cycle::Sell => [
                        "基金 / 股票代码（如 019547 / sh600519）",
                        "卖出金额",
                        "卖出日（YYYY-MM-DD）",
                        "费率 %（默认 0）",
                        "卖出份额（可留空）",
                    ],
                    Cycle::Once => [
                        "基金 / 股票代码（如 019547 / usNVDA）",
                        "买入金额",
                        "买入日（YYYY-MM-DD）",
                        "费率 %（默认 0）",
                        "",
                    ],
                    Cycle::Daily | Cycle::Weekly | Cycle::Monthly => [
                        "基金 / 股票代码（如 019547 / usNVDA）",
                        "每期定投金额",
                        "起始日（YYYY-MM-DD）",
                        "费率 %（如 0.15，默认 0）",
                        "截止日（可留空）",
                    ],
                };
                let focus_hwnd = windows::Win32::UI::Input::KeyboardAndMouse::GetFocus();
                for (i, frame) in state.layout.field_rects.iter().enumerate() {
                    if labels[i].is_empty() {
                        continue;
                    }
                    draw_centered_text(
                        hdc,
                        RECT {
                            left: frame.left + s(2.0),
                            top: frame.top - s(20.0),
                            right: frame.right,
                            bottom: frame.top - s(2.0),
                        },
                        labels[i],
                        state.resources.small_font,
                        pal.text_muted,
                        true,
                    );
                    let focused =
                        focus_hwnd == GetDlgItem(hwnd, EDIT_CODE + i as i32).unwrap_or_default();
                    fill_round_rect(
                        hdc,
                        *frame,
                        s(8.0),
                        pal.surface,
                        Some(if focused {
                            pal.focus_border
                        } else {
                            pal.input_border
                        }),
                    );
                }

                // Inline error message + Add button
                if !state.error_msg.is_empty() {
                    draw_centered_text(
                        hdc,
                        RECT {
                            left: state.layout.list_card.left,
                            top: state.layout.add_rect.top,
                            right: state.layout.add_rect.left - s(10.0),
                            bottom: state.layout.add_rect.bottom,
                        },
                        &state.error_msg,
                        state.resources.small_font,
                        pal.danger,
                        true,
                    );
                }
                let add_bg = if state.hover == Hover::Add {
                    pal.btn_secondary_hover
                } else {
                    pal.btn_secondary
                };
                fill_round_rect(
                    hdc,
                    state.layout.add_rect,
                    s(8.0),
                    add_bg,
                    Some(pal.focus_border),
                );
                draw_centered_text(
                    hdc,
                    state.layout.add_rect,
                    if state.editing.is_some() {
                        "更新此条"
                    } else {
                        "+ 添加到清单"
                    },
                    state.resources.btn_font,
                    pal.focus_border,
                    false,
                );

                // List card container
                fill_round_rect(
                    hdc,
                    state.layout.list_card,
                    s(10.0),
                    pal.surface,
                    Some(pal.border),
                );
                draw_centered_text(
                    hdc,
                    RECT {
                        left: state.layout.list_card.left + s(12.0),
                        top: state.layout.list_card.top + s(4.0),
                        right: state.layout.list_card.right - s(12.0),
                        bottom: state.layout.list_card.top + s(26.0),
                    },
                    &format!("已配置策略（{}）", state.entries.len()),
                    state.resources.small_font,
                    pal.text_muted,
                    true,
                );

                if state.entries.is_empty() {
                    draw_centered_text(
                        hdc,
                        RECT {
                            top: state.layout.list_card.top + s(28.0),
                            ..state.layout.list_card
                        },
                        "暂未添加策略，在上方选择类型并填写后点击「+ 添加到清单」",
                        state.resources.small_font,
                        pal.text_muted,
                        false,
                    );
                } else {
                    let visible = state.layout.visible_rows();
                    for slot in 0..visible {
                        let idx = state.scroll + slot;
                        let Some(item) = state.entries.get(idx) else {
                            break;
                        };
                        let rr = state.layout.row_rect(slot);
                        let row_hov = state.hover == Hover::Row(idx) || state.editing == Some(idx);
                        fill_round_rect(
                            hdc,
                            rr,
                            s(7.0),
                            if row_hov {
                                pal.btn_secondary_hover
                            } else {
                                pal.surface_alt
                            },
                            None,
                        );
                        // Kind tag pill
                        let tag_r = RECT {
                            left: rr.left + s(8.0),
                            top: rr.top + s(5.0),
                            right: rr.left + s(68.0),
                            bottom: rr.bottom - s(5.0),
                        };
                        fill_round_rect(hdc, tag_r, s(6.0), pal.pill_bg, Some(pal.border));
                        draw_centered_text(
                            hdc,
                            tag_r,
                            kind_label(Cycle::ALL[item.kind]),
                            state.resources.small_font,
                            pal.focus_border,
                            false,
                        );
                        let summary =
                            format!("{}   金额 {}   {}", item.code, item.amount, item.start);
                        let del_r = state.layout.del_rect(rr);
                        draw_centered_text(
                            hdc,
                            RECT {
                                left: tag_r.right + s(10.0),
                                top: rr.top,
                                right: del_r.left - s(8.0),
                                bottom: rr.bottom,
                            },
                            &summary,
                            state.resources.body_font,
                            pal.text,
                            true,
                        );
                        let del_hov = state.hover == Hover::Delete(idx);
                        if del_hov {
                            fill_round_rect(hdc, del_r, s(6.0), pal.close_hover, None);
                        }
                        draw_centered_text(
                            hdc,
                            del_r,
                            "删除",
                            state.resources.small_font,
                            if del_hov { pal.danger } else { pal.text_muted },
                            false,
                        );
                    }
                }

                // Footer buttons
                let cancel_bg = if state.hover == Hover::Cancel {
                    pal.btn_secondary_hover
                } else {
                    pal.btn_secondary
                };
                fill_round_rect(
                    hdc,
                    state.layout.cancel_rect,
                    s(8.0),
                    cancel_bg,
                    Some(pal.input_border),
                );
                draw_centered_text(
                    hdc,
                    state.layout.cancel_rect,
                    "取消",
                    state.resources.btn_font,
                    pal.text,
                    false,
                );
                let save_bg = if state.hover == Hover::Save {
                    pal.btn_primary_hover
                } else {
                    pal.btn_primary
                };
                fill_round_rect(hdc, state.layout.save_rect, s(8.0), save_bg, None);
                draw_centered_text(
                    hdc,
                    state.layout.save_rect,
                    &format!("保存 ({})", state.entries.len()),
                    state.resources.btn_font,
                    pal.btn_primary_fg,
                    false,
                );
            },
        );
        let _ = EndPaint(hwnd, &ps);
    }
}
