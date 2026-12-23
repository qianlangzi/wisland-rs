use super::{CompactTimerView, D2D_POINT_2F, D2D1_ELLIPSE, PaintContext, Rgba, d2d_color};

impl CompactTimerView {
    pub(crate) fn accent(&self) -> Rgba {
        if !self.running {
            Rgba::rgb(0x8e8e93)
        } else if self.is_break {
            Rgba::rgb(0x30d158)
        } else {
            Rgba::rgb(0xff9f0a)
        }
    }

    pub(crate) fn clock_text(&self) -> String {
        let hrs = self.remaining_s / 3600;
        let mins = (self.remaining_s % 3600) / 60;
        let secs = self.remaining_s % 60;
        if hrs > 0 {
            format!("{hrs}:{mins:02}:{secs:02}")
        } else {
            format!("{mins:02}:{secs:02}")
        }
    }

    pub(crate) fn paint_ring(&self, paint: PaintContext<'_>, cx: f32, cy: f32, radius: f32) {
        let PaintContext {
            ctx,
            palette,
            alpha,
            ..
        } = paint;
        let track = d2d_color(palette.track, alpha);
        let fg = d2d_color(self.accent(), alpha);
        let ellipse = D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: cx, y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            if let Some(brush) = crate::d2d::solid_brush(ctx, &track) {
                ctx.DrawEllipse(&ellipse, &brush, 2.2, None);
            }
            let frac = self.progress.clamp(0.0, 1.0);
            if frac <= 0.01 {
                return;
            }
            if frac >= 0.995 {
                if let Some(brush) = crate::d2d::solid_brush(ctx, &fg) {
                    ctx.DrawEllipse(&ellipse, &brush, 2.2, None);
                }
                return;
            }
            // Approximate circular arc with short polyline segments (zero factory allocation overhead).
            let steps = ((frac * 28.0).ceil() as usize).max(3);
            let start = -std::f32::consts::FRAC_PI_2;
            let sweep = frac * std::f32::consts::TAU;
            if let Some(brush) = crate::d2d::solid_brush(ctx, &fg) {
                let mut prev = D2D_POINT_2F {
                    x: cx + radius * start.cos(),
                    y: cy + radius * start.sin(),
                };
                for i in 1..=steps {
                    let a = start + sweep * (i as f32 / steps as f32);
                    let next = D2D_POINT_2F {
                        x: cx + radius * a.cos(),
                        y: cy + radius * a.sin(),
                    };
                    ctx.DrawLine(prev, next, &brush, 2.2, None);
                    prev = next;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clock_preserves_hour_boundary_and_pause_color() {
        let mut timer = CompactTimerView {
            remaining_s: 3599,
            progress: 0.,
            running: true,
            is_break: false,
        };
        assert_eq!(timer.clock_text(), "59:59");
        assert_eq!(timer.accent(), Rgba::rgb(0xff9f0a));
        timer.remaining_s = 3600;
        timer.is_break = true;
        assert_eq!(timer.clock_text(), "1:00:00");
        assert_eq!(timer.accent(), Rgba::rgb(0x30d158));
        timer.running = false;
        assert_eq!(timer.accent(), Rgba::rgb(0x8e8e93));
    }
}
