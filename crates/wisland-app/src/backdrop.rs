use wisland_core::shape::{Edge, RectF};
use wisland_win32::{
    CapturedBackdrop, capture_screen_region_for_window, compute_luminance_and_sig,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub hwnd: isize,
    pub origin: (i32, i32),
    pub size: (u32, u32),
    pub excluded: bool,
    pub edge: Edge,
}

/// The theme needs every luminance reading, even when the renderer already
/// has the texture. Only send pixels that a renderer can actually consume.
pub(crate) struct Sample {
    pub luminance: f32,
    pub texture: Option<CapturedBackdrop>,
}

impl Sample {
    fn prepare(frame: CapturedBackdrop, dpi: f32, reusable: Option<u64>) -> Self {
        Self {
            luminance: frame.luminance,
            texture: (reusable != Some(frame.signature)).then(|| blur(frame, dpi)),
        }
    }
}

pub(crate) fn blur(mut frame: CapturedBackdrop, dpi: f32) -> CapturedBackdrop {
    wisland_render::blur_backdrop_in_place(
        &mut frame.rgba,
        frame.width as usize,
        frame.height as usize,
        dpi,
    );
    frame
}

impl Viewport {
    pub(crate) fn sample(self, body: RectF, dpi: f32, reusable: Option<u64>) -> Option<Sample> {
        self.capture(body, dpi)
            .map(|frame| Sample::prepare(frame, dpi, reusable))
    }

    pub(crate) fn capture(self, body: RectF, dpi: f32) -> Option<CapturedBackdrop> {
        let (w, h) = self.size;
        let mut frame = capture_screen_region_for_window(
            self.hwnd,
            !self.excluded,
            self.origin.0,
            self.origin.1,
            w as i32,
            h as i32,
            8,
        )?;
        let sx = dpi * frame.width as f32 / w as f32;
        let sy = dpi * frame.height as f32 / h as f32;
        let rect = RectF {
            x: body.x * sx,
            y: body.y * sy,
            w: body.w * sx,
            h: body.h * sy,
        };
        sample_region(&mut frame, rect);
        // The glass texture follows the animated body. The theme follows a stable
        // patch of the underlying application, including content below its title bar.
        frame.luminance = anchor_luminance(&frame, rect, self.edge, sx, sy);
        Some(frame)
    }
}

fn anchor_luminance(frame: &CapturedBackdrop, body: RectF, edge: Edge, sx: f32, sy: f32) -> f32 {
    let center = body.center();
    let mut sum = 0.0;
    let mut count = 0;
    // Use the same 192 x 104 DIP patch in mini, compact and expanded states.
    // A single narrow, focused title strip cannot outweigh the page itself.
    for depth in (12..116).step_by(4) {
        for offset in (-94..96).step_by(4) {
            let (x, y) = match edge {
                Edge::Top => (center.x + offset as f32 * sx, body.y + depth as f32 * sy),
                Edge::Bottom => (
                    center.x + offset as f32 * sx,
                    body.y + body.h - depth as f32 * sy,
                ),
                Edge::Left => (body.x + depth as f32 * sx, center.y + offset as f32 * sy),
                Edge::Right => (
                    body.x + body.w - depth as f32 * sx,
                    center.y + offset as f32 * sy,
                ),
            };
            if x < 0. || y < 0. || x >= frame.width as f32 || y >= frame.height as f32 {
                continue;
            }
            let i = (y as usize * frame.width as usize + x as usize) * 4;
            let rgb = &frame.rgba[i..i + 3];
            sum += 0.2126 * rgb[0] as f32 + 0.7152 * rgb[1] as f32 + 0.0722 * rgb[2] as f32;
            count += 1;
        }
    }
    if count == 0 {
        frame.luminance
    } else {
        sum / (count as f32 * 255.)
    }
}

// Hash the visible glass separately, so changes elsewhere do not force redraws.
fn sample_region(frame: &mut CapturedBackdrop, r: RectF) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let x0 = (r.x.floor().max(0.0) as usize).min(w);
    let y0 = (r.y.floor().max(0.0) as usize).min(h);
    let x1 = ((r.x + r.w).ceil().max(0.0) as usize).min(w);
    let y1 = ((r.y + r.h).ceil().max(0.0) as usize).min(h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let mut area = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        let row = y * w;
        area.extend_from_slice(&frame.rgba[(row + x0) * 4..(row + x1) * 4]);
    }
    (frame.luminance, frame.signature) = compute_luminance_and_sig(&area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisland_core::theme::ThemeState;

    #[test]
    fn same_glass_keeps_theme_samples_but_skips_the_texture() {
        let frame = CapturedBackdrop {
            width: 2,
            height: 1,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
            luminance: 0.72,
            signature: 42,
        };
        let same = Sample::prepare(frame.clone(), 2., Some(42));
        assert_eq!(same.luminance, 0.72);
        assert!(same.texture.is_none());
        let expected = blur(frame.clone(), 2.);
        assert_ne!(expected.rgba, frame.rgba);
        for previous in [None, Some(41)] {
            assert_eq!(
                Sample::prepare(frame.clone(), 2., previous).texture,
                Some(expected.clone())
            );
        }
    }

    #[test]
    fn title_strip_does_not_flip_theme_on_hover_or_focus() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let mut frame = CapturedBackdrop {
                width: 128,
                height: 128,
                rgba: vec![0; 128 * 128 * 4],
                luminance: 0.,
                signature: 0,
            };
            for y in 0..128 {
                for x in 0..128 {
                    let depth = match edge {
                        Edge::Top => y,
                        Edge::Bottom => 127 - y,
                        Edge::Left => x,
                        Edge::Right => 127 - x,
                    };
                    if depth < 10 {
                        frame.rgba[(128 * y + x) * 4..(128 * y + x) * 4 + 3].fill(255);
                    }
                }
            }
            for depth in [2.5, 9., 100.] {
                let rect = if edge.is_horizontal() {
                    RectF {
                        x: 27.,
                        y: if edge == Edge::Top { 0. } else { 128. - depth },
                        w: 74.,
                        h: depth,
                    }
                } else {
                    RectF {
                        x: if edge == Edge::Left { 0. } else { 128. - depth },
                        y: 27.,
                        w: depth,
                        h: 74.,
                    }
                };
                let value = anchor_luminance(&frame, rect, edge, 0.25, 0.25);
                assert!(value < 0.44);
                let mut light = frame.clone();
                light.rgba.iter_mut().for_each(|b| *b = 255 - *b);
                assert!(anchor_luminance(&light, rect, edge, 0.25, 0.25) > 0.58);
            }
        }
    }

    #[test]
    fn sample_region_measures_pill_footprint_and_drives_auto_theme() {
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
        sample_region(&mut frame, r);
        assert_eq!(frame.luminance, 0.);
        let mut theme = ThemeState::default();
        for i in 0..40 {
            theme.feed_luminance(1.0, i as f64 / 8.);
        }
        assert!(!theme.palette().dark);
        for i in 40..84 {
            theme.feed_luminance(frame.luminance, i as f64 / 8.);
        }
        assert!(theme.palette().dark);
    }
}
