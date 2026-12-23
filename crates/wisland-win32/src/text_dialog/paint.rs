use super::*;

pub(super) fn paint(hwnd: HWND, state: &DialogState) {
    let pal = DialogPalette::for_theme(state.dark);
    let s = |v: f32| (v * state.dpi_scale).round() as i32;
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
                state.input_frame.top
            } else {
                0
            },
            |hdc| {
                let footer = RECT {
                    top: state.ok_rect.top - s(14.0),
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

                // Title
                let title_r = RECT {
                    left: state.input_frame.left,
                    top: s(4.0),
                    right: state.close_rect.left - s(8.0),
                    bottom: state.header_h,
                };
                draw_centered_text(
                    hdc,
                    title_r,
                    &state.title,
                    state.resources.title_font,
                    pal.text,
                    true,
                );

                if !state.hint.is_empty() {
                    let hint = RECT {
                        top: state.header_h - s(8.0),
                        bottom: state.input_frame.top - s(6.0),
                        right: state.input_frame.right,
                        ..title_r
                    };
                    draw_centered_text(
                        hdc,
                        hint,
                        &state.hint,
                        state.resources.btn_font,
                        pal.text_muted,
                        true,
                    );
                }

                // Soft circular neutral close button (no harsh red box)
                if state.hover == HoverTarget::Close {
                    fill_round_rect(hdc, state.close_rect, s(14.0), pal.close_hover, None);
                }
                draw_centered_text(
                    hdc,
                    state.close_rect,
                    "×",
                    state.resources.title_font,
                    if state.hover == HoverTarget::Close {
                        pal.text
                    } else {
                        pal.text_muted
                    },
                    false,
                );

                // Input rounded surface container (clean 8px radius + full focus ring)
                if state.mode != Mode::Confirm {
                    for i in 0..state.fields.len().max(1) {
                        let frame = state.field_rect(i);
                        if let Some((label, _)) = state.fields.get(i) {
                            let label_rect = RECT {
                                left: state.input_frame.left,
                                right: frame.left - s(8.),
                                ..frame
                            };
                            draw_centered_text(
                                hdc,
                                label_rect,
                                label,
                                state.resources.body_font,
                                pal.text_muted,
                                true,
                            );
                        }
                        let focused = state.mode != Mode::View
                            && windows::Win32::UI::Input::KeyboardAndMouse::GetFocus()
                                == GetDlgItem(hwnd, EDIT_ID + i as i32).unwrap_or_default();
                        fill_round_rect(
                            hdc,
                            frame,
                            s(8.0),
                            pal.surface,
                            Some(if focused {
                                pal.focus_border
                            } else {
                                pal.input_border
                            }),
                        );
                    }
                }

                // Compact right-aligned pill-rounded footer buttons
                if state.mode != Mode::View {
                    let cancel_bg = if state.hover == HoverTarget::Cancel {
                        pal.btn_secondary_hover
                    } else {
                        pal.btn_secondary
                    };
                    fill_round_rect(
                        hdc,
                        state.cancel_rect,
                        s(8.0),
                        cancel_bg,
                        Some(pal.input_border),
                    );
                    draw_centered_text(
                        hdc,
                        state.cancel_rect,
                        "取消",
                        state.resources.btn_font,
                        pal.text,
                        false,
                    );
                }
                let ok_bg = if state.hover == HoverTarget::Ok {
                    pal.btn_primary_hover
                } else {
                    pal.btn_primary
                };
                fill_round_rect(hdc, state.ok_rect, s(8.0), ok_bg, None);
                draw_centered_text(
                    hdc,
                    state.ok_rect,
                    if state.mode == Mode::View {
                        "关闭"
                    } else {
                        "确定"
                    },
                    state.resources.btn_font,
                    pal.btn_primary_fg,
                    false,
                );
            },
        );
        let _ = EndPaint(hwnd, &ps);
    }
}
