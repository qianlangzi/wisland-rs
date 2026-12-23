use std::time::{Duration, Instant};

use wisland_core::{
    shape::{Edge, RectF},
    state::IslandMode,
};
use wisland_render::{GlassFrame, GpuPreference, LiquidGlassRenderer, RenderError};
use wisland_win32::DirectCompositionHost;

use crate::config_sync::viewport_size;

// Reuse the full chain across brief pointer excursions. Keep the delay
// shorter than the driver's idle trim so the compact allocation wins at rest.
const SHRINK_DELAY: Duration = Duration::from_secs(2);

/// None means the small buffer is allowed. Reopening during the grace period
/// keeps the existing full-size chain. Ambient compact animations need no resize.
#[derive(Default)]
pub(crate) struct BufferPolicy {
    last_full: Option<Instant>,
}

impl BufferPolicy {
    pub fn update(&mut self, now: Instant, mode: IslandMode, expanded: bool, moving: bool) -> bool {
        let was_compact = self.last_full.is_none();
        if expanded || mode != IslandMode::Anchored || (moving && !was_compact) {
            self.last_full = Some(now);
        } else if self
            .last_full
            .is_some_and(|t| now.duration_since(t) >= SHRINK_DELAY)
        {
            self.last_full = None;
        }
        was_compact != self.last_full.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Buffer {
    pub size: (u32, u32),
    origin: (u32, u32),
}

impl Buffer {
    fn full(size: (u32, u32)) -> Self {
        Self {
            size,
            origin: (0, 0),
        }
    }

    // Keep the full length along the dock so moving along that edge is free.
    // Round only once, in physical pixels, including for fractional DPI.
    pub fn compact(full: (u32, u32), edge: Edge, scale: f32, dpi: f32) -> Self {
        let (w, h) = full;
        let small = viewport_size(edge, scale, false);
        let size = if edge.is_horizontal() {
            (w, h.min((small.1 * dpi).ceil() as u32))
        } else {
            (w.min((small.0 * dpi).ceil() as u32), h)
        };
        Self {
            size,
            origin: (
                if edge == Edge::Right { w - size.0 } else { 0 },
                if edge == Edge::Bottom { h - size.1 } else { 0 },
            ),
        }
    }

    fn fits(&self, b: RectF, d: f32, full: (u32, u32)) -> bool {
        // The widest shadow is a 14 DIP stroke translated down 1.5 DIP.
        // At the actual window edges clipping is identical to the full surface.
        let (x, y) = self.origin;
        (x == 0 || (b.x - 10.) * d >= x as f32)
            && (y == 0 || (b.y - 10.) * d >= y as f32)
            && (x + self.size.0 == full.0 || (b.x + b.w + 10.) * d <= (x + self.size.0) as f32)
            && (y + self.size.1 == full.1 || (b.y + b.h + 10.) * d <= (y + self.size.1) as f32)
    }
}

pub(crate) struct Composition {
    host: DirectCompositionHost,
    pub policy: BufferPolicy,
    pub adapter: AdapterCheck,
}

// Use the startup preference, even if the settings panel has staged changes
// that require a restart. A burst of wake/display notifications gets one check.
pub(crate) struct AdapterCheck {
    preference: GpuPreference,
    due: Option<Instant>,
}

impl AdapterCheck {
    fn new(preference: GpuPreference) -> Self {
        Self {
            preference,
            due: None,
        }
    }

    pub fn schedule(&mut self, now: Instant) {
        if self.preference == GpuPreference::Auto {
            self.due = Some(now + Duration::from_secs(1));
        }
    }

    pub fn pending(&self) -> bool {
        self.due.is_some()
    }

    pub fn take_if_ready(&mut self, now: Instant, idle: bool) -> bool {
        idle && self.due.take_if(|at| now >= *at).is_some()
    }
}

impl Composition {
    pub fn new(
        host: DirectCompositionHost,
        expanded: bool,
        now: Instant,
        preference: GpuPreference,
    ) -> Self {
        Self {
            host,
            adapter: AdapterCheck::new(preference),
            policy: BufferPolicy {
                last_full: expanded.then_some(now),
            },
        }
    }

    pub fn render(
        &self,
        renderer: &mut LiquidGlassRenderer,
        frame: &GlassFrame<'_>,
        full: (u32, u32),
        scale: f32,
    ) -> Result<(), RenderError> {
        let mut buffer = Buffer::full(full);
        if self.policy.last_full.is_none() && frame.expanded.is_none() {
            let strip = Buffer::compact(full, frame.edge, scale, frame.dpi_scale);
            if strip.fits(frame.paths.bounds(frame.body_rect), frame.dpi_scale, full) {
                buffer = strip;
            }
        }
        renderer.render_composed(frame, buffer.size, buffer.origin, |chain, origin| {
            self.host.present_at(chain, origin)?;
            tracing::debug!(?buffer, "published island buffer");
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_changes_coalesce_and_respect_explicit_gpu_choices() {
        let start = Instant::now();
        let later = start + Duration::from_secs(1);
        for preference in [
            GpuPreference::Auto,
            GpuPreference::LowPower,
            GpuPreference::HighPerformance,
            GpuPreference::Software,
        ] {
            let mut check = AdapterCheck::new(preference);
            assert!(!check.pending());
            assert!(!check.take_if_ready(start, true));
            check.schedule(start);
            check.schedule(later);
            assert_eq!(check.pending(), preference == GpuPreference::Auto);
            assert!(!check.take_if_ready(later, true));
            let ready = later + Duration::from_secs(1);
            assert!(!check.take_if_ready(ready, false));
            assert_eq!(
                check.take_if_ready(ready, true),
                preference == GpuPreference::Auto
            );
            assert!(!check.pending());
            assert!(!check.take_if_ready(ready, true));
        }
    }

    #[test]
    fn expand_immediately_shrink_only_after_settling() {
        let mut p = BufferPolicy::default();
        let now = Instant::now();
        let anchored = IslandMode::Anchored;
        assert!(!p.update(now, anchored, false, true));
        assert!(p.update(now, anchored, true, true));
        let closing = now + Duration::from_secs(1);
        assert!(!p.update(closing, anchored, false, true));
        let reopen = closing + SHRINK_DELAY / 2;
        assert!(!p.update(reopen, anchored, false, false));
        assert!(!p.update(reopen, anchored, true, false));
        assert!(!p.update(closing + SHRINK_DELAY, anchored, false, false));
        assert!(p.update(reopen + SHRINK_DELAY, anchored, false, false));
        assert!(!p.update(reopen + SHRINK_DELAY, anchored, false, false));
        assert!(p.update(reopen + SHRINK_DELAY, IslandMode::Dragging, false, false));
        assert!(!p.update(
            reopen + 2 * SHRINK_DELAY,
            IslandMode::Snapping,
            false,
            false
        ));
        assert!(p.update(reopen + 3 * SHRINK_DELAY, anchored, false, false));
    }

    #[test]
    fn compact_strip_follows_all_four_edges_and_rejects_overflow() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            for dpi in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
                for scale in [0.5, 1., 1.25, 2.5] {
                    let (w, h) = (900. * scale, 680. * scale);
                    let full = ((w * dpi).round() as u32, (h * dpi).round() as u32);
                    let strip = Buffer::compact(full, edge, scale, dpi);
                    assert!(strip.size.0 * strip.size.1 < full.0 * full.1);
                    if edge == Edge::Right {
                        assert_eq!(strip.origin.0 + strip.size.0, full.0);
                    }
                    if edge == Edge::Bottom {
                        assert_eq!(strip.origin.1 + strip.size.1, full.1);
                    }
                    let body = RectF {
                        x: if edge == Edge::Right {
                            w - 80. * scale
                        } else {
                            0.
                        },
                        y: if edge == Edge::Bottom {
                            h - 60. * scale
                        } else {
                            0.
                        },
                        w: 80. * scale,
                        h: 60. * scale,
                    };
                    assert!(strip.fits(body, dpi, full));
                    assert!(!strip.fits(RectF { x: 0., y: 0., w, h }, dpi, full));
                }
            }
        }
    }
}
