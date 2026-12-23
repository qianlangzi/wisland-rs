use super::*;

pub(super) fn paint(
    paint: PaintContext<'_>,
    brands: &BrandIcons,
    cover: Option<&ID2D1Bitmap1>,
    body: RectF,
    state: &CompactRenderState,
    edge: Edge,
) {
    match state.mode {
        CompactViewMode::Clock => paint_clock(paint, body, state, brands),
        CompactViewMode::Pet => paint_pet_mode(paint, body, state, brands, edge),
        CompactViewMode::Media => paint_media(paint, body, state, brands, cover),
        CompactViewMode::Monitor => paint_monitor(paint, body, state),
        CompactViewMode::Volume => paint_volume(paint, body, state),
        CompactViewMode::Activity => paint_activity(paint, body, state),
    }
}

fn paint_clock(
    paint: PaintContext<'_>,
    body: RectF,
    state: &CompactRenderState,
    brands: &BrandIcons,
) {
    // Left: bold HH:MM
    draw_clock(
        paint.ctx,
        paint.formats,
        &state.time_text,
        D2D_RECT_F {
            left: body.x + 18.0,
            top: body.y,
            right: body.x + 84.0,
            bottom: body.y + body.h,
        },
        paint.text(),
        false,
    );

    // Center: unread notification source brand chips
    let side_w = state.side_extra_horizontal();
    let right_w = side_w
        + if state.weather_temp.is_some() {
            72.0
        } else {
            14.0
        };
    paint_badges(
        paint.ctx,
        brands,
        RectF {
            x: body.x + 74.0,
            y: body.y,
            w: (body.w - 74.0 - right_w).max(0.0),
            h: body.h,
        },
        &state.badges,
        paint.alpha,
    );

    // Right: weather glyph + temperature
    if let Some(temp) = &state.weather_temp {
        let g = state.weather_glyph.unwrap_or(Glyphs::CLOUD);
        let g_str = g.to_string();
        draw_text(
            paint.ctx,
            &paint.formats.icon_sm,
            &g_str,
            D2D_RECT_F {
                left: body.x + body.w - 64.0 - side_w,
                top: body.y,
                right: body.x + body.w - 44.0 - side_w,
                bottom: body.y + body.h,
            },
            paint.secondary_text(),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_text(
            paint.ctx,
            &paint.formats.body_medium,
            temp,
            D2D_RECT_F {
                left: body.x + body.w - 44.0 - side_w,
                top: body.y,
                right: body.x + body.w - 16.0 - side_w,
                bottom: body.y + body.h,
            },
            paint.text(),
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
    }
    if let Some(timer) = &state.timer {
        paint_compact_timer_pill(
            paint,
            timer,
            body.x + body.w - 70.0,
            body.y + body.h * 0.5,
            true,
        );
    } else if let Some(dl) = &state.download {
        paint_compact_download_pill(
            paint.ctx,
            paint.formats,
            dl,
            body.x + body.w - 72.0,
            body.y + body.h * 0.5,
            paint.palette,
            paint.alpha,
        );
    }
}

fn paint_pet_mode(
    paint: PaintContext<'_>,
    body: RectF,
    state: &CompactRenderState,
    brands: &BrandIcons,
    edge: Edge,
) {
    let badge_w = state.pet_badge_width();
    let mut center = state.pet_center(body, edge);
    let scale = (body.h / 36.).min(1.0);
    if state.pet.pack_frame.is_none() {
        center.y -= 1.5 * scale;
    }
    let pet_bounds = if badge_w > 0.0 {
        RectF {
            x: body.x,
            y: body.y,
            w: (body.w - badge_w - 6.0).max(0.0),
            h: body.h,
        }
    } else {
        body
    };
    let radius = if badge_w > 0.0 { 12.0 } else { 0.0 };
    paint_pet(paint, center, pet_bounds, radius, state.pet, scale);
    if badge_w > 0.0 {
        paint_badges(
            paint.ctx,
            brands,
            RectF {
                x: body.x + body.w - badge_w - 6.0,
                y: body.y,
                w: badge_w,
                h: body.h,
            },
            &state.badges,
            paint.alpha,
        );
    }
}

fn paint_media(
    paint: PaintContext<'_>,
    body: RectF,
    state: &CompactRenderState,
    brands: &BrandIcons,
    cover: Option<&ID2D1Bitmap1>,
) {
    if !state.media_playing && state.media_title.is_empty() {
        draw_text(
            paint.ctx,
            &paint.formats.icon_sm,
            &Glyphs::MUSIC.to_string(),
            D2D_RECT_F {
                left: body.x + 16.0,
                top: body.y,
                right: body.x + 36.0,
                bottom: body.y + body.h,
            },
            paint.secondary_text(),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_text(
            paint.ctx,
            &paint.formats.body_medium,
            "未在播放",
            D2D_RECT_F {
                left: body.x + 40.0,
                top: body.y,
                right: body.x + body.w - 16.0,
                bottom: body.y + body.h,
            },
            paint.secondary_text(),
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        return;
    }

    // Left: rounded album cover (or soft rounded music note chip) matching compact.py
    let cover_rect = RectF {
        x: body.x + 10.0,
        y: body.y + (body.h - 26.0) * 0.5,
        w: 26.0,
        h: 26.0,
    };
    if let Some(bmp) = cover {
        draw_cover_rounded(paint.ctx, bmp, cover_rect, 7.0, paint.alpha);
    } else {
        let chip_r = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cover_rect.x,
                top: cover_rect.y,
                right: cover_rect.x + cover_rect.w,
                bottom: cover_rect.y + cover_rect.h,
            },
            radiusX: 6.0,
            radiusY: 6.0,
        };
        let chip_bg = d2d_color(paint.palette.card, (1.4 * paint.alpha).min(1.0));
        unsafe {
            if let Some(b) = crate::d2d::solid_brush(paint.ctx, &chip_bg) {
                paint.ctx.FillRoundedRectangle(&chip_r, &b);
            }
        }
        draw_text(
            paint.ctx,
            &paint.formats.icon_sm,
            &Glyphs::MUSIC.to_string(),
            chip_r.rect,
            d2d_color(paint.palette.text, 0.85 * paint.alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let (badge_w, side_w) = state.media_accessories();
    let label_bounds = D2D_RECT_F {
        left: cover_rect.x + cover_rect.w + 10.,
        top: body.y,
        right: body.x + body.w - 78. - badge_w - side_w,
        bottom: body.y + body.h,
    };
    paint_media_label(paint.ctx, paint.formats, state, label_bounds, paint.text());

    // Right: 4-bar live WASAPI equalizer + play/pause glyph + optional timer ring / download pill + optional badges
    let eq_x = body.x + body.w - 68.0 - badge_w - side_w;
    paint_equalizer(
        paint.ctx,
        eq_x,
        body.y + body.h * 0.5,
        &state.bars,
        bar_color(state, paint.palette, paint.alpha),
    );
    paint_play_control(
        paint.ctx,
        paint.formats,
        state,
        state.media_play_rect(body, Edge::Top),
        paint.palette,
        paint.alpha,
    );
    if let Some(timer) = &state.timer {
        paint_compact_timer_pill(
            paint,
            timer,
            body.x + body.w - badge_w - 28.0,
            body.y + body.h * 0.5,
            false,
        );
    } else if let Some(dl) = &state.download {
        paint_compact_download_pill(
            paint.ctx,
            paint.formats,
            dl,
            body.x + body.w - badge_w - 70.0,
            body.y + body.h * 0.5,
            paint.palette,
            paint.alpha,
        );
    }
    if badge_w > 0.0 {
        paint_badges(
            paint.ctx,
            brands,
            RectF {
                x: body.x + body.w - badge_w - 8.0,
                y: body.y,
                w: badge_w,
                h: body.h,
            },
            &state.badges,
            paint.alpha,
        );
    }
}

fn paint_monitor(paint: PaintContext<'_>, body: RectF, state: &CompactRenderState) {
    let m = &state.monitor;
    let (down, up) = m.transfer_rates();
    let down_col = d2d_color(Rgba::rgb(0x30D158), paint.alpha);
    let up_col = d2d_color(Rgba::rgb(0x64D2FF), paint.alpha);
    let cpu_col = if m.cpu_pct >= 80 {
        d2d_color(Rgba::rgb(0xFF9F0A), paint.alpha)
    } else {
        paint.text()
    };
    let ram_col = if m.ram_pct >= 85 {
        d2d_color(Rgba::rgb(0xFF9F0A), paint.alpha)
    } else {
        paint.secondary_text()
    };
    draw_text(
        paint.ctx,
        &paint.formats.label_sm,
        down,
        D2D_RECT_F {
            left: body.x + 14.0,
            top: body.y,
            right: body.x + 74.0,
            bottom: body.y + body.h,
        },
        down_col,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_text(
        paint.ctx,
        &paint.formats.label_sm,
        up,
        D2D_RECT_F {
            left: body.x + 74.0,
            top: body.y,
            right: body.x + 132.0,
            bottom: body.y + body.h,
        },
        up_col,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let cpu_s = format!("CPU {}%", m.cpu_pct);
    let ram_s = format!("RAM {}%", m.ram_pct);
    draw_text(
        paint.ctx,
        &paint.formats.label_sm,
        &cpu_s,
        D2D_RECT_F {
            left: body.x + 138.0,
            top: body.y,
            right: body.x + 206.0,
            bottom: body.y + body.h,
        },
        cpu_col,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_text(
        paint.ctx,
        &paint.formats.label_sm,
        &ram_s,
        D2D_RECT_F {
            left: body.x + 206.0,
            top: body.y,
            right: body.x + 274.0,
            bottom: body.y + body.h,
        },
        ram_col,
        DWRITE_TEXT_ALIGNMENT_TRAILING,
    );
    if let Some(timer) = &state.timer {
        paint_compact_timer_pill(
            paint,
            timer,
            body.x + body.w - 70.0,
            body.y + body.h * 0.5,
            true,
        );
    }
}

fn paint_volume(paint: PaintContext<'_>, body: RectF, state: &CompactRenderState) {
    let icon = if state.muted || state.volume <= 0.001 {
        Glyphs::MUTE
    } else if state.volume < 0.4 {
        Glyphs::VOLUME_LOW
    } else {
        Glyphs::VOLUME
    };
    draw_text(
        paint.ctx,
        &paint.formats.icon_md,
        &icon.to_string(),
        D2D_RECT_F {
            left: body.x + 14.0,
            top: body.y,
            right: body.x + 36.0,
            bottom: body.y + body.h,
        },
        paint.text(),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    let bar_x = body.x + 44.0;
    let bar_w = (body.w - 98.0).max(40.0);
    let bar_y = body.y + (body.h - 5.0) * 0.5;
    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: bar_x,
            top: bar_y,
            right: bar_x + bar_w,
            bottom: bar_y + 5.0,
        },
        radiusX: 2.5,
        radiusY: 2.5,
    };
    let fill_w = bar_w
        * if state.muted {
            0.0
        } else {
            state.volume.clamp(0.0, 1.0)
        };
    let fill = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: bar_x,
            top: bar_y,
            right: bar_x + fill_w.max(0.0),
            bottom: bar_y + 5.0,
        },
        radiusX: 2.5,
        radiusY: 2.5,
    };
    unsafe {
        if let Some(tb) =
            crate::d2d::solid_brush(paint.ctx, &d2d_color(paint.palette.track, paint.alpha))
        {
            paint.ctx.FillRoundedRectangle(&track, &tb);
        }
        if fill_w > 1.0
            && let Some(fb) =
                crate::d2d::solid_brush(paint.ctx, &d2d_color(paint.palette.fill, paint.alpha))
        {
            paint.ctx.FillRoundedRectangle(&fill, &fb);
        }
    }
    let pct = if state.muted {
        "静音".to_string()
    } else {
        format!("{}%", (state.volume.clamp(0.0, 1.0) * 100.0).round() as u32)
    };
    draw_text(
        paint.ctx,
        &paint.formats.body_sub,
        &pct,
        D2D_RECT_F {
            left: body.x + body.w - 48.0,
            top: body.y,
            right: body.x + body.w - 14.0,
            bottom: body.y + body.h,
        },
        paint.secondary_text(),
        DWRITE_TEXT_ALIGNMENT_TRAILING,
    );
}

fn paint_activity(paint: PaintContext<'_>, body: RectF, state: &CompactRenderState) {
    if let Some(act) = &state.activity {
        let acc = act.accent.unwrap_or(paint.palette.on);
        draw_text(
            paint.ctx,
            &paint.formats.icon_md,
            &act.glyph.to_string(),
            D2D_RECT_F {
                left: body.x + 14.0,
                top: body.y,
                right: body.x + 36.0,
                bottom: body.y + body.h,
            },
            d2d_color(acc, paint.alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        if let Some(progress) = act.progress {
            let frac = progress.clamp(0.0, 1.0);
            let pct_w = if act.sub.is_empty() { 0.0 } else { 38.0 };
            let bar_w = 56.0_f32.min((body.w - 120.0 - pct_w).max(28.0));
            let bar_right = body.x + body.w - 14.0 - pct_w;
            let bar_left = (bar_right - bar_w).max(body.x + 104.0);
            let bar_h = 5.0;
            let bar_y = body.y + (body.h - bar_h) * 0.5;
            draw_text(
                paint.ctx,
                &paint.formats.body_medium,
                &act.title,
                D2D_RECT_F {
                    left: body.x + 40.0,
                    top: body.y,
                    right: (bar_left - 8.0).max(body.x + 48.0),
                    bottom: body.y + body.h,
                },
                paint.text(),
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            let track_rect = RectF {
                x: bar_left,
                y: bar_y,
                w: (bar_right - bar_left).max(8.0),
                h: bar_h,
            };
            crate::expanded::fill_rounded(
                paint.ctx,
                track_rect,
                2.5,
                d2d_color(paint.palette.track, paint.alpha),
            );
            if frac > 0.01 {
                crate::expanded::fill_rounded(
                    paint.ctx,
                    RectF {
                        w: (track_rect.w * frac).max(5.0),
                        ..track_rect
                    },
                    2.5,
                    d2d_color(acc, paint.alpha),
                );
            }
            if !act.sub.is_empty() {
                draw_text(
                    paint.ctx,
                    &paint.formats.label_sm,
                    &act.sub,
                    D2D_RECT_F {
                        left: bar_right + 4.0,
                        top: body.y,
                        right: body.x + body.w - 12.0,
                        bottom: body.y + body.h,
                    },
                    paint.secondary_text(),
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                );
            }
        } else {
            let combined = if act.sub.is_empty() {
                act.title.clone()
            } else {
                format!("{}  {}", act.title, act.sub)
            };
            draw_text(
                paint.ctx,
                &paint.formats.body_medium,
                &combined,
                D2D_RECT_F {
                    left: body.x + 40.0,
                    top: body.y,
                    right: body.x + body.w - 14.0,
                    bottom: body.y + body.h,
                },
                paint.text(),
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
    }
}

fn paint_compact_timer_pill(
    paint: PaintContext<'_>,
    timer: &CompactTimerView,
    x: f32,
    cy: f32,
    show_clock: bool,
) {
    let PaintContext {
        ctx,
        formats,
        palette,
        alpha,
    } = paint;
    let r = 9.0_f32;
    let cx = x + r + 2.0;
    timer.paint_ring(paint, cx, cy, r);
    if show_clock {
        let label = timer.clock_text();
        draw_text(
            ctx,
            &formats.label_sm,
            &label,
            D2D_RECT_F {
                left: cx + r + 4.0,
                top: cy - 10.0,
                right: cx + r + 52.0,
                bottom: cy + 10.0,
            },
            d2d_color(palette.text, alpha),
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    } else {
        let label = if timer.remaining_s < 60 {
            format!("{}", timer.remaining_s)
        } else {
            format!("{}", timer.remaining_s.div_ceil(60).min(99))
        };
        draw_text(
            ctx,
            &formats.home_number,
            &label,
            D2D_RECT_F {
                left: cx - r,
                top: cy - r,
                right: cx + r,
                bottom: cy + r,
            },
            d2d_color(palette.text, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}

fn paint_compact_download_pill(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    dl: &CompactDownloadView,
    x: f32,
    cy: f32,
    palette: &Palette,
    alpha: f32,
) {
    let pill = RectF {
        x,
        y: cy - 10.5,
        w: 62.0,
        h: 21.0,
    };
    let accent = Rgba::rgb(0x30D158);
    crate::expanded::fill_rounded(ctx, pill, 10.5, d2d_color(accent, 0.20 * alpha));
    let label = if dl.speed_text.is_empty() {
        "↓下载".to_string()
    } else {
        format!("↓{}", dl.speed_text)
    };
    draw_text(
        ctx,
        &formats.label_sm,
        &label,
        D2D_RECT_F {
            left: pill.x + 2.0,
            top: pill.y,
            right: pill.x + pill.w - 2.0,
            bottom: pill.y + pill.h,
        },
        d2d_color(palette.text, alpha),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
}

fn paint_badges(
    ctx: &ID2D1DeviceContext,
    brands: &BrandIcons,
    rect: RectF,
    badges: &[String],
    alpha: f32,
) {
    if badges.is_empty() || rect.w < BADGE_ICON {
        return;
    }
    let total = badge_extent(badges.len(), BADGE_ICON, IDLE_ICON_GAP, 0.0);
    let mut x = rect.x + (rect.w - total) * 0.5;
    let y = rect.y + (rect.h - BADGE_ICON) * 0.5;
    for kind in badges.iter().take(BADGE_LIMIT) {
        paint_kind_icon(
            ctx,
            brands,
            RectF {
                x,
                y,
                w: BADGE_ICON,
                h: BADGE_ICON,
            },
            kind,
            alpha,
        );
        x += BADGE_ICON + IDLE_ICON_GAP;
    }
}
