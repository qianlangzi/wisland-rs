use wisland_core::shape::{Edge, RectF};
use wisland_win32::{CapturedBackdrop, capture_screen_region, compute_luminance_and_sig};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub origin: (i32, i32),
    pub size: (u32, u32),
    pub excluded: bool,
    pub edge: Edge,
}

impl Viewport {
    pub fn read(self, body: RectF, dpi: f32) -> Option<CapturedBackdrop> {
        let (w, h) = self.size;
        let mut frame = capture_screen_region(self.origin.0, self.origin.1, w as i32, h as i32, 8)?;
        let sx = dpi * frame.width as f32 / w as f32;
        let sy = dpi * frame.height as f32 / h as f32;
        let pad = if self.excluded { 0. } else { 16. };
        let rect = RectF {
            x: (body.x - pad) * sx,
            y: (body.y - pad) * sy,
            w: (body.w + 2. * pad) * sx,
            h: (body.h + 2. * pad) * sy,
        };
        prepare(&mut frame, rect, self.edge, self.excluded);
        Some(frame)
    }
}

// The transparent host is much larger than the pill. Sample near the pill, not
// across the entire monitor. When visible to screen capture, extend the clean
// strip just outside its shadow so neither text nor tint feeds back into glass.
fn prepare(frame: &mut CapturedBackdrop, r: RectF, edge: Edge, excluded: bool) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let x0 = (r.x.floor() as usize).min(w);
    let y0 = (r.y.floor() as usize).min(h);
    let x1 = ((r.x + r.w).ceil() as usize).min(w);
    let y1 = ((r.y + r.h).ceil() as usize).min(h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let mut area = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = (y * w + x) * 4;
            if !excluded {
                let source = match edge {
                    Edge::Top if y1 < h => y1 * w + x,
                    Edge::Bottom if y0 > 0 => (y0 - 1) * w + x,
                    Edge::Left if x1 < w => y * w + x1,
                    Edge::Right if x0 > 0 => y * w + x0 - 1,
                    _ if x0 > 0 => y * w + x0 - 1,
                    _ if x1 < w => y * w + x1,
                    _ => return,
                } * 4;
                frame.rgba.copy_within(source..source + 4, i);
            }
            area.extend_from_slice(&frame.rgba[i..i + 4]);
        }
    }
    (frame.luminance, frame.signature) = compute_luminance_and_sig(&area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisland_core::theme::ThemeState;
    #[test]
    fn visible_pill_does_not_sample_itself_and_static_background_completes_switch() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let mut frame = CapturedBackdrop {
                width: 8,
                height: 8,
                rgba: vec![255; 256],
                luminance: 0.,
                signature: 0,
            };
            for y in 2..6 {
                frame.rgba[(y * 8 + 2) * 4..(y * 8 + 6) * 4].fill(0);
            }
            let r = RectF {
                x: 2.,
                y: 2.,
                w: 4.,
                h: 4.,
            };
            prepare(&mut frame, r, edge, true);
            assert_eq!(frame.luminance, 0.);
            prepare(&mut frame, r, edge, false);
            assert_eq!(frame.luminance, 1.);
            let mut theme = ThemeState::default();
            for i in 0..40 {
                theme.feed_luminance(frame.luminance, i as f64 / 8.);
            }
            assert!(!theme.palette().dark);
            for i in 40..84 {
                theme.feed_luminance(0., i as f64 / 8.);
            }
            assert!(theme.palette().dark);
        }
    }
}
