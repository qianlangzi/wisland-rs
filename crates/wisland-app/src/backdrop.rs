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

impl Viewport {
    pub fn read(self, body: RectF, dpi: f32) -> Option<CapturedBackdrop> {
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
        Some(frame)
    }
}

// The transparent host is much larger than the pill. Compute luminance and
// change signature strictly over the pill's own footprint so unrelated desktop
// areas outside the island do not skew auto-theme or trigger redundant uploads.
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
