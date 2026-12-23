use super::*;

pub(super) fn paint_play_control(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    state: &CompactRenderState,
    play: RectF,
    palette: &Palette,
    alpha: f32,
) {
    let rect = D2D_RECT_F {
        left: play.x,
        top: play.y,
        right: play.x + play.w,
        bottom: play.y + play.h,
    };
    if state.can_play_pause && (state.play_hover || state.play_pressed) {
        let bg = d2d_color(
            palette.text,
            if state.play_pressed {
                0.22 * alpha
            } else {
                0.12 * alpha
            },
        );
        unsafe {
            if let Some(brush) = crate::d2d::solid_brush(ctx, &bg) {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 14.,
                        radiusY: 14.,
                    },
                    &brush,
                );
            }
        }
    }
    let glyph = if !state.can_play_pause {
        Glyphs::VOLUME
    } else if state.media_playing {
        Glyphs::PAUSE
    } else {
        Glyphs::PLAY
    };
    draw_text(
        ctx,
        &formats.media_control,
        &glyph.to_string(),
        rect,
        d2d_color(palette.text, alpha),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
}

pub(super) fn marquee(elapsed: f32, full: f32) -> f32 {
    let phase = elapsed.rem_euclid(2. + (full + 40.) / 34.);
    (phase - 2.).max(0.) * 34.
}

pub(super) fn paint_media_label(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    state: &CompactRenderState,
    rect: D2D_RECT_F,
    color: D2D1_COLOR_F,
) {
    use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
    let width = rect.right - rect.left;
    if width <= 0. {
        return;
    }
    let elapsed = (state.anim_time_s - state.label_since).max(0.);
    let k = if state.quiet || state.previous_label.is_empty() {
        1.
    } else {
        1. - (1. - (elapsed / 0.32).min(1.)).powi(3)
    };
    let draw = |text: &str, x: f32, y: f32, w: f32, a: f32, center: bool| {
        draw_text(
            ctx,
            &formats.media_line,
            text,
            D2D_RECT_F {
                left: rect.left + x,
                right: rect.left + x + w,
                top: rect.top + y,
                bottom: rect.bottom + y,
            },
            D2D1_COLOR_F {
                a: color.a * a,
                ..color
            },
            if center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            },
        );
    };
    let center = state.lyric_line.is_some();
    unsafe {
        ctx.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
    }
    if k < 1. {
        draw(&state.previous_label, 0., -9. * k, width, 1. - k, center);
    }
    let y = 9. * (1. - k);
    let label = if state.media_label.is_empty() {
        state.lyric_line.as_deref().unwrap_or(&state.media_title)
    } else {
        &state.media_label
    };
    if state.label_width <= width || state.quiet {
        draw(label, 0., y, width, k, center);
    } else {
        let offset = marquee(elapsed, state.label_width);
        draw(label, -offset, y, state.label_width + 4., k, false);
        let next = state.label_width + 40. - offset;
        if next < width {
            draw(label, next, y, state.label_width + 4., k, false);
        }
    }
    unsafe {
        ctx.PopAxisAlignedClip();
    }
}

impl CompactRenderState {
    pub fn advance_bars(&mut self, dt: f32) {
        let level = if self.media_playing {
            (self.audio_peak * 1.6).clamp(0., 1.)
        } else {
            0.
        };
        let blend = 1. - (-26. * dt).exp();
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let i = i as f32;
            let pulse = (self.anim_time_s * (7.3 + i * 2.1) + i * 1.7).sin().powi(2);
            let target = 0.18 + level * (0.55 + 0.45 * pulse);
            *bar += (target - *bar) * blend;
        }
    }
}

pub(super) fn bar_color(state: &CompactRenderState, palette: &Palette, alpha: f32) -> D2D1_COLOR_F {
    let mut c = d2d_color(palette.text, alpha * 0.88);
    if let Some(accent) = state.accent {
        let tint = d2d_color(accent, 1.);
        let weight = if palette.dark { 0.56 } else { 0.36 };
        c.r += (tint.r - c.r) * weight;
        c.g += (tint.g - c.g) * weight;
        c.b += (tint.b - c.b) * weight;
    }
    c
}

pub(super) fn paint_equalizer(
    ctx: &ID2D1DeviceContext,
    x: f32,
    cy: f32,
    bars: &[f32; 4],
    color: D2D1_COLOR_F,
) {
    unsafe {
        if let Some(brush) = crate::d2d::solid_brush(ctx, &color) {
            for (i, bar) in bars.iter().enumerate() {
                let h = 4. + 14. * bar;
                let bx = x + i as f32 * 7.;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bx,
                        top: cy - h * 0.5,
                        right: bx + 3.6,
                        bottom: cy + h * 0.5,
                    },
                    radiusX: 1.8,
                    radiusY: 1.8,
                };
                ctx.FillRoundedRectangle(&rr, &brush);
            }
        }
    }
}
