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
        CompactViewMode::Monitor => paint_monitor(paint, body, state, brands),
        CompactViewMode::Media => paint_media(paint, body, state, brands, cover),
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
    let cx = body.x + body.w * 0.5;
    let strip = badge_extent(state.badges.len(), V_ICON, V_ICON_GAP, 0.0);
    let has_w = state.weather_temp.is_some();
    let block = 18.0 + if strip > 0.0 { 5.0 + strip } else { 0.0 } + if has_w { 19.0 } else { 0.0 };
    let y0 = body.y + (body.h - block) * 0.5;
    draw_clock(
        paint.ctx,
        paint.formats,
        &state.time_text,
        D2D_RECT_F {
            left: body.x + 2.0,
            top: y0,
            right: body.x + body.w - 2.0,
            bottom: y0 + 18.0,
        },
        paint.text(),
        true,
    );
    let mut cur_y = y0 + 22.0;
    for kind in state.badges.iter().take(BADGE_LIMIT) {
        paint_kind_icon(
            paint.ctx,
            brands,
            RectF {
                x: cx - V_ICON * 0.5,
                y: cur_y,
                w: V_ICON,
                h: V_ICON,
            },
            kind,
            paint.alpha,
        );
        cur_y += V_ICON + V_ICON_GAP;
    }
    if let Some(temp) = &state.weather_temp {
        let wy = if strip > 0.0 { cur_y + 3.0 } else { y0 + 20.0 };
        draw_text(
            paint.ctx,
            &paint.formats.label_sm,
            temp,
            D2D_RECT_F {
                left: body.x + 2.0,
                top: wy,
                right: body.x + body.w - 2.0,
                bottom: wy + 15.0,
            },
            paint.secondary_text(),
            DWRITE_TEXT_ALIGNMENT_CENTER,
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
    let scale = (body.w / 64.).min(0.9);
    let badge_h = badge_extent(state.badges.len(), V_ICON, V_ICON_GAP, 14.0);
    let pet_bounds = if badge_h > 0.0 {
        RectF {
            x: body.x,
            y: body.y,
            w: body.w,
            h: (body.h - badge_h).max(0.0),
        }
    } else {
        body
    };
    let radius = if badge_h > 0.0 { 10.0 } else { 0.0 };
    paint_pet(
        paint,
        state.pet_center(body, edge),
        pet_bounds,
        radius,
        state.pet,
        scale,
    );
    paint_v_badge_column(paint.ctx, brands, body, &state.badges, paint.alpha);
}

fn paint_monitor(
    paint: PaintContext<'_>,
    body: RectF,
    state: &CompactRenderState,
    brands: &BrandIcons,
) {
    let m = &state.monitor;
    let (down, up) = m.transfer_rates();
    let cpu_s = format!("C{}%", m.cpu_pct);
    let ram_s = format!("R{}%", m.ram_pct);
    let lines = [
        (down, d2d_color(Rgba::rgb(0x30D158), paint.alpha)),
        (up, d2d_color(Rgba::rgb(0x64D2FF), paint.alpha)),
        (cpu_s.as_str(), paint.text()),
        (ram_s.as_str(), paint.secondary_text()),
    ];
    let mut y = body.y + 14.0;
    for (txt, col) in lines {
        draw_text(
            paint.ctx,
            &paint.formats.label_sm,
            txt,
            D2D_RECT_F {
                left: body.x + 2.0,
                top: y,
                right: body.x + body.w - 2.0,
                bottom: y + 18.0,
            },
            col,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        y += 22.0;
    }
    paint_v_badge_column(paint.ctx, brands, body, &state.badges, paint.alpha);
}

fn paint_media(
    paint: PaintContext<'_>,
    body: RectF,
    state: &CompactRenderState,
    brands: &BrandIcons,
    cover: Option<&ID2D1Bitmap1>,
) {
    let cx = body.x + body.w * 0.5;
    let cover_rect = RectF {
        x: cx - 14.0,
        y: body.y + 10.0,
        w: 28.0,
        h: 28.0,
    };
    if let Some(bmp) = cover {
        draw_cover_rounded(paint.ctx, bmp, cover_rect, 7.0, paint.alpha);
    } else {
        let chip = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cover_rect.x,
                top: cover_rect.y,
                right: cover_rect.x + cover_rect.w,
                bottom: cover_rect.y + cover_rect.h,
            },
            radiusX: 7.0,
            radiusY: 7.0,
        };
        unsafe {
            if let Ok(b) = paint.ctx.CreateSolidColorBrush(
                &d2d_color(paint.palette.card, (1.4 * paint.alpha).min(1.0)),
                None,
            ) {
                paint.ctx.FillRoundedRectangle(&chip, &b);
            }
        }
        draw_text(
            paint.ctx,
            &paint.formats.icon_sm,
            &Glyphs::MUSIC.to_string(),
            chip.rect,
            paint.text(),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    paint
        .formats
        .side_caption
        .paint(paint.ctx, state, body, paint.text());
    if state.media_title.is_empty() && !state.media_playing {
        paint_v_badge_column(paint.ctx, brands, body, &state.badges, paint.alpha);
        return;
    }
    paint_equalizer(
        paint.ctx,
        cx - 12.3,
        body.y + 84.0,
        &state.bars,
        bar_color(state, paint.palette, paint.alpha),
    );
    paint_play_control(
        paint.ctx,
        paint.formats,
        state,
        state.media_play_rect(body, Edge::Left),
        paint.palette,
        paint.alpha,
    );
    paint_v_badge_column(paint.ctx, brands, body, &state.badges, paint.alpha);
}

fn paint_volume(paint: PaintContext<'_>, body: RectF, state: &CompactRenderState) {
    let cx = body.x + body.w * 0.5;
    let icon = if state.muted || state.volume <= 0.001 {
        Glyphs::MUTE
    } else {
        Glyphs::VOLUME
    };
    draw_text(
        paint.ctx,
        &paint.formats.icon_sm,
        &icon.to_string(),
        D2D_RECT_F {
            left: body.x,
            top: body.y + 10.0,
            right: body.x + body.w,
            bottom: body.y + 30.0,
        },
        paint.text(),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    let val = if state.muted {
        "静音".to_string()
    } else {
        format!("{}", (state.volume.clamp(0.0, 1.0) * 100.0).round() as u32)
    };
    draw_text(
        paint.ctx,
        &paint.formats.body_sub,
        &val,
        D2D_RECT_F {
            left: body.x,
            top: body.y + 30.0,
            right: body.x + body.w,
            bottom: body.y + 48.0,
        },
        paint.text(),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    let track_h = (body.h - 84.0).max(20.0);
    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: cx - 2.5,
            top: body.y + 52.0,
            right: cx + 2.5,
            bottom: body.y + 52.0 + track_h,
        },
        radiusX: 2.5,
        radiusY: 2.5,
    };
    let fill_h = if state.muted {
        0.0
    } else {
        track_h * state.volume.clamp(0.0, 1.0)
    };
    unsafe {
        if let Some(tb) =
            crate::d2d::solid_brush(paint.ctx, &d2d_color(paint.palette.track, paint.alpha))
        {
            paint.ctx.FillRoundedRectangle(&track, &tb);
        }
        if fill_h > 1.0 {
            let fill = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: track.rect.left,
                    top: track.rect.bottom - fill_h,
                    right: track.rect.right,
                    bottom: track.rect.bottom,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            };
            if let Some(fb) =
                crate::d2d::solid_brush(paint.ctx, &d2d_color(paint.palette.text, paint.alpha))
            {
                paint.ctx.FillRoundedRectangle(&fill, &fb);
            }
        }
    }
    draw_text(
        paint.ctx,
        &paint.formats.label_sm,
        "音量",
        D2D_RECT_F {
            left: body.x,
            top: body.y + body.h - 20.0,
            right: body.x + body.w,
            bottom: body.y + body.h - 6.0,
        },
        paint.muted_text(),
        DWRITE_TEXT_ALIGNMENT_CENTER,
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
                left: body.x,
                top: body.y + 18.0,
                right: body.x + body.w,
                bottom: body.y + 42.0,
            },
            d2d_color(acc, paint.alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_text(
            paint.ctx,
            &paint.formats.label_sm,
            &act.title,
            D2D_RECT_F {
                left: body.x + 4.0,
                top: body.y + 46.0,
                right: body.x + body.w - 4.0,
                bottom: body.y + 68.0,
            },
            paint.text(),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        if !act.sub.is_empty() {
            draw_text(
                paint.ctx,
                &paint.formats.label_sm,
                &act.sub,
                D2D_RECT_F {
                    left: body.x + 4.0,
                    top: body.y + 70.0,
                    right: body.x + body.w - 4.0,
                    bottom: body.y + 92.0,
                },
                paint.secondary_text(),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }
}

fn paint_v_badge_column(
    ctx: &ID2D1DeviceContext,
    brands: &BrandIcons,
    body: RectF,
    badges: &[String],
    alpha: f32,
) {
    if badges.is_empty() {
        return;
    }
    let strip = badge_extent(badges.len(), V_ICON, V_ICON_GAP, 0.0);
    let x = body.x + body.w * 0.5 - V_ICON * 0.5;
    let mut y = body.y + body.h - 6.0 - strip;
    for kind in badges.iter().take(BADGE_LIMIT) {
        paint_kind_icon(
            ctx,
            brands,
            RectF {
                x,
                y,
                w: V_ICON,
                h: V_ICON,
            },
            kind,
            alpha,
        );
        y += V_ICON + V_ICON_GAP;
    }
}
