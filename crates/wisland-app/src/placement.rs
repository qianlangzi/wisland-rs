use std::path::Path;

use serde_json::json;
use wisland_core::{
    config::Config,
    shape::{Edge, PointF, RectF},
    state::IslandGeometry,
};
use wisland_win32::IslandWindow;

/// Geometry uses display coordinates. Only rendering and hit tests use client coordinates.
pub struct Placement {
    pub work: RectF,
    pub dpi: f32,
    origin: (i32, i32),
    display_name: Option<String>,
    pending_avoidance: Option<f32>,
}

impl Placement {
    pub fn update_work_area(
        &mut self,
        work: RectF,
        geometry: &mut IslandGeometry,
        fraction: f32,
    ) -> bool {
        if self.work == work {
            return false;
        }
        self.work = work;
        self.pending_avoidance = None;
        geometry.update_anchored_bounds(work, fraction.clamp(0., 1.));
        true
    }

    pub fn adjust_for_blockers(
        &mut self,
        window: &IslandWindow,
        geometry: &mut IslandGeometry,
        fraction: f32,
        avoid: bool,
    ) -> bool {
        let obstacles = if avoid {
            wisland_win32::foreign_topmost_blockers(window.hwnd(), self.dpi)
        } else {
            Vec::new()
        };
        self.apply_obstacles(geometry, fraction, &obstacles, avoid)
    }

    fn apply_obstacles(
        &mut self,
        geometry: &mut IslandGeometry,
        fraction: f32,
        obstacles: &[RectF],
        debounce: bool,
    ) -> bool {
        let work = self.work;
        let horizontal = geometry.edge.is_horizontal();
        let (start, span, length) = if horizontal {
            (work.x, work.w, geometry.w.target)
        } else {
            (work.y, work.h, geometry.h.target)
        };
        let preferred = start + span * fraction.clamp(0., 1.);
        let spans: Vec<_> = obstacles
            .iter()
            .filter_map(|r| {
                // Only edge overlays compete for this anchor. A tooltip or a
                // floating panel deep inside an expanded page must not move it.
                let on_edge = match geometry.edge {
                    Edge::Top => r.y < work.y + 10. && r.y + r.h > work.y,
                    Edge::Bottom => r.y + r.h > work.y + work.h - 10. && r.y < work.y + work.h,
                    Edge::Left => r.x < work.x + 10. && r.x + r.w > work.x,
                    Edge::Right => r.x + r.w > work.x + work.w - 10. && r.x < work.x + work.w,
                };
                let (from, size) = if horizontal { (r.x, r.w) } else { (r.y, r.h) };
                (on_edge && size < span * 0.8).then_some((from, from + size))
            })
            .collect();
        let half = length / 2. + wisland_core::state::FILLET + wisland_core::state::EDGE_MARGIN;
        let center = if spans.is_empty() {
            preferred
        } else {
            wisland_win32::nearest_free_center(preferred, half, start, start + span, &spans, 8.)
                .unwrap_or(preferred)
        };
        if (center - geometry.anchor_target()).abs() < 1. {
            self.pending_avoidance = None;
            return false;
        }
        if debounce
            && self
                .pending_avoidance
                .is_none_or(|last| (last - center).abs() >= 2.)
        {
            self.pending_avoidance = Some(center);
            return false;
        }
        self.pending_avoidance = None;
        geometry.slide_to(center);
        true
    }

    pub fn new(work: RectF, dpi: f32) -> Self {
        Self {
            work,
            dpi,
            origin: (0, 0),
            display_name: None,
            pending_avoidance: None,
        }
    }

    pub fn to_client(&self, geometry: &IslandGeometry) -> IslandGeometry {
        geometry.relative_to(PointF::new(
            self.origin.0 as f32 / self.dpi,
            self.origin.1 as f32 / self.dpi,
        ))
    }

    pub fn client_to_display(&self, point: PointF) -> PointF {
        PointF::new(
            point.x + self.origin.0 as f32 / self.dpi,
            point.y + self.origin.1 as f32 / self.dpi,
        )
    }

    pub fn resize_window(
        &mut self,
        window: &IslandWindow,
        center: PointF,
        (width, height): (f32, f32),
    ) -> bool {
        let origin = window_origin(self.work, center, width, height, self.dpi);
        if !window.place_viewport(origin, width, height) {
            return false;
        }
        self.origin = window.screen_origin();
        true
    }

    pub fn position_window(
        &mut self,
        window: &IslandWindow,
        center: PointF,
        width: f32,
        height: f32,
    ) -> bool {
        let origin = window_origin(self.work, center, width, height, self.dpi);
        let previous = self.origin;
        self.origin = window.screen_origin();
        if self.origin != origin {
            window.set_position(origin.0, origin.1);
            self.origin = window.screen_origin();
        }
        previous != self.origin
    }

    pub fn drag_to(
        &mut self,
        geometry: &mut IslandGeometry,
        pointer: PointF,
        offset: PointF,
    ) -> bool {
        if let Some((work, dpi, name)) = IslandWindow::monitor_at(pointer)
            && (work != self.work || dpi != self.dpi)
        {
            let old_dpi = self.dpi;
            self.work = work;
            self.dpi = dpi;
            self.display_name = Some(name);
            let visible_center = self.drag_center(
                PointF::new(geometry.cx.x * old_dpi, geometry.cy.x * old_dpi),
                PointF::default(),
                (geometry.w.x, geometry.h.x),
            );
            geometry.change_work_area(work, visible_center);
        }
        let center = self.drag_center(pointer, offset, (geometry.w.x, geometry.h.x));
        let moved = center != PointF::new(geometry.cx.target, geometry.cy.target);
        geometry.drag_to(center);
        moved
    }

    fn drag_center(&self, point: PointF, offset: PointF, (width, height): (f32, f32)) -> PointF {
        PointF::new(
            clamp_center(
                point.x / self.dpi + offset.x,
                self.work.x,
                self.work.w,
                width,
            ),
            clamp_center(
                point.y / self.dpi + offset.y,
                self.work.y,
                self.work.h,
                height,
            ),
        )
    }

    pub fn finish_drag(&mut self, geometry: &mut IslandGeometry, config: &mut Config, path: &Path) {
        self.pending_avoidance = None;
        geometry.end_drag();
        let (edge, start, extent, target) = match geometry.edge {
            Edge::Top => ("top", self.work.x, self.work.w, geometry.cx.target),
            Edge::Bottom => ("bottom", self.work.x, self.work.w, geometry.cx.target),
            Edge::Left => ("left", self.work.y, self.work.h, geometry.cy.target),
            Edge::Right => ("right", self.work.y, self.work.h, geometry.cy.target),
        };
        config.set("island.edge", json!(edge));
        config.set(
            "island.pos",
            json!(((target - start) / extent.max(1.0)).clamp(0.0, 1.0)),
        );
        if let Some(name) = &self.display_name {
            config.set("island.screen_name", json!(name));
        }
        if let Err(error) = config.save(path) {
            tracing::warn!(%error, "could not save island placement");
        }
    }
}

fn clamp_center(value: f32, start: f32, extent: f32, size: f32) -> f32 {
    let inset = size.max(0.0).min(extent) / 2.0;
    value.clamp(start + inset, start + extent - inset)
}

fn window_origin(work: RectF, center: PointF, width: f32, height: f32, dpi: f32) -> (i32, i32) {
    let x = (center.x - width / 2.0).clamp(work.x, work.x + (work.w - width).max(0.0));
    let y = (center.y - height / 2.0).clamp(work.y, work.y + (work.h - height).max(0.0));
    ((x * dpi).round() as i32, (y * dpi).round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisland_core::{state::IslandMode, theme::MotionMode};

    fn settle(geometry: &mut IslandGeometry) {
        for _ in 0..180 {
            geometry.step(1. / 60.);
        }
        assert_eq!(geometry.mode, IslandMode::Anchored);
    }

    #[test]
    fn compact_anchor_survives_clamping_and_repeated_page_resizes() {
        let work = RectF {
            x: -1536.,
            y: -192.,
            w: 1536.,
            h: 960.,
        };
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            for fraction in [0.12, 0.5, 0.88] {
                let mut geometry = IslandGeometry::new(work, edge, fraction, 160., 36.);
                let along = |g: &IslandGeometry| if edge.is_horizontal() { g.cx.x } else { g.cy.x };
                let start = along(&geometry);
                let small = crate::viewport_size(edge, 1., false);
                let large = crate::viewport_size(edge, 1., true);
                if edge.is_horizontal() {
                    assert_eq!(small.0, large.0);
                } else {
                    assert_eq!(small.1, large.1);
                }
                for _ in 0..8 {
                    for height in [240., 400., 150., 318.] {
                        geometry.set_expanded(true, height);
                        for _ in 0..9 {
                            geometry.step(1. / 60.);
                            if fraction == 0.5 {
                                assert!((along(&geometry) - start).abs() < 0.01);
                            }
                        }
                    }
                    geometry.set_expanded(false, 0.);
                    geometry.set_compact_size(44., 10.);
                    settle(&mut geometry);
                    assert!((along(&geometry) - start).abs() < 0.01);
                    geometry.set_compact_size(160., 36.);
                    settle(&mut geometry);
                    assert!((along(&geometry) - start).abs() < 0.01);
                }
            }
        }
    }

    #[test]
    fn avoidance_ignores_transient_windows_and_never_leaves_mini_mode() {
        let work = RectF {
            x: 0.,
            y: 0.,
            w: 1536.,
            h: 960.,
        };
        let mut placement = Placement::new(work, 2.);
        let mut geometry = IslandGeometry::new(work, Edge::Top, 0.5, 44., 10.);
        let blocker = RectF {
            x: 700.,
            y: 0.,
            w: 136.,
            h: 32.,
        };
        let below = RectF { y: 50., ..blocker };
        for obstacles in [&[below][..], &[blocker], &[], &[blocker]] {
            assert!(!placement.apply_obstacles(&mut geometry, 0.5, obstacles, true));
            assert_eq!(geometry.cx.x, 768.);
        }
        assert!(placement.apply_obstacles(&mut geometry, 0.5, &[blocker], true));
        assert_eq!(geometry.mode, IslandMode::Anchored);
        settle(&mut geometry);
        assert!(geometry.cx.x < 700.);
        assert!(!placement.apply_obstacles(&mut geometry, 0.5, &[], true));
        assert!(placement.apply_obstacles(&mut geometry, 0.5, &[], true));
        settle(&mut geometry);
        assert_eq!(geometry.cx.x, 768.);
        assert_eq!((geometry.w.x, geometry.h.x), (44., 10.));
    }

    #[test]
    fn drag_release_near_center_snaps_then_tracks_display_changes() {
        let work = RectF {
            x: -1440.,
            y: 0.,
            w: 1440.,
            h: 900.,
        };
        let mut placement = Placement::new(work, 1.5);
        let mut geometry = IslandGeometry::new(work, Edge::Top, 0.25, 150., 34.);
        geometry.begin_drag();
        geometry.drag_to(PointF::new(-712., 40.));
        geometry.end_drag();
        settle(&mut geometry);
        assert_eq!(geometry.cx.x, -720.);
        let wider = RectF {
            x: -1600.,
            w: 1600.,
            ..work
        };
        assert!(placement.update_work_area(wider, &mut geometry, 0.5));
        assert_eq!(geometry.cx.x, -800.);
    }

    #[test]
    fn former_host_edge_does_not_attract_or_clip_the_island() {
        let work = RectF {
            x: 0.0,
            y: 0.0,
            w: 1536.0,
            h: 960.0,
        };
        let mut placement = Placement::new(work, 2.0);
        let mut geometry = IslandGeometry::new(work, Edge::Top, 0.5, 220.0, 36.0);
        geometry.motion_mode = MotionMode::Quiet;
        geometry.begin_drag();
        // The old host's left edge was at x=318 DIP. This body crosses it.
        let drop = PointF::new(398.0, 198.0);
        geometry.drag_to(drop);
        geometry.step(1.0 / 60.0);
        assert!(geometry.build_paths().neck.is_none());
        placement.origin = window_origin(work, drop, 900.0, 680.0, 2.0);
        let local = placement.to_client(&geometry);
        assert!(local.cx.x - local.w.x / 2.0 > 0.0);
        geometry.end_drag();
        assert_eq!(geometry.edge, Edge::Top);
        for _ in 0..180 {
            geometry.step(1.0 / 60.0);
        }
        assert_eq!(geometry.mode, IslandMode::Anchored);
        assert_eq!(geometry.cy.x - geometry.h.x / 2.0, 0.0);
    }

    #[test]
    fn all_four_edges_follow_the_selected_display_with_negative_origin() {
        let work = RectF {
            x: -1440.0,
            y: -100.0,
            w: 1440.0,
            h: 880.0,
        };
        for (edge, point) in [
            (Edge::Left, PointF::new(-1360.0, 340.0)),
            (Edge::Right, PointF::new(-80.0, 340.0)),
            (Edge::Top, PointF::new(-720.0, -82.0)),
            (Edge::Bottom, PointF::new(-720.0, 762.0)),
        ] {
            let mut geometry = IslandGeometry::new(work, Edge::Top, 0.5, 160.0, 36.0);
            geometry.begin_drag();
            geometry.drag_to(point);
            // Release in the same frame as the last pointer sample.
            geometry.end_drag();
            assert_eq!(geometry.edge, edge);
            for _ in 0..180 {
                geometry.step(1.0 / 60.0);
            }
            assert_eq!(geometry.mode, IslandMode::Anchored);
            let center = PointF::new(geometry.cx.x, geometry.cy.x);
            let origin = window_origin(work, center, 900.0, 680.0, 1.25);
            let actual = match edge {
                Edge::Left => origin.0,
                Edge::Right => origin.0 + 1125,
                Edge::Top => origin.1,
                Edge::Bottom => origin.1 + 850,
            };
            let expected = match edge {
                Edge::Left => -1800,
                Edge::Right => 0,
                Edge::Top => -125,
                Edge::Bottom => 975,
            };
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn native_viewport_and_contour_touch_the_same_display_edge() {
        wisland_win32::enable_per_monitor_dpi();
        let (work, dpi) = IslandWindow::monitor_work_rect(0, "");
        let width = 900.0_f32.min(work.w);
        let height = 680.0_f32.min(work.h);
        let window = IslandWindow::new(width, height, "Wisland placement regression").unwrap();
        let mut placement = Placement::new(work, dpi);
        for edge in [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left] {
            let geometry = IslandGeometry::new(work, edge, 0.5, 160.0, 70.0);
            placement.position_window(
                &window,
                PointF::new(geometry.cx.x, geometry.cy.x),
                width,
                height,
            );
            let local = placement.to_client(&geometry);
            let body = RectF {
                x: local.cx.x - local.w.x / 2.0,
                y: local.cy.x - local.h.x / 2.0,
                w: local.w.x,
                h: local.h.x,
            };
            let contour = local.build_paths().bounds(body);
            let origin = window.screen_origin();
            let (actual, expected) = match edge {
                Edge::Left => (origin.0 as f32 + body.x * dpi, work.x * dpi),
                Edge::Right => (
                    origin.0 as f32 + (body.x + body.w) * dpi,
                    (work.x + work.w) * dpi,
                ),
                Edge::Top => (origin.1 as f32 + body.y * dpi, work.y * dpi),
                Edge::Bottom => (
                    origin.1 as f32 + (body.y + body.h) * dpi,
                    (work.y + work.h) * dpi,
                ),
            };
            assert!(
                (actual - expected).abs() < 0.5,
                "{edge:?} {actual} ≠ {expected}"
            );
            // The contour intentionally overdraws the display edge by 1.5 logical pixels.
            assert!(contour.x >= if edge == Edge::Left { -2.0 } else { -0.5 });
            assert!(contour.y >= if edge == Edge::Top { -2.0 } else { -0.5 });
            assert!(contour.x + contour.w <= width + if edge == Edge::Right { 2.0 } else { 0.5 });
            assert!(contour.y + contour.h <= height + if edge == Edge::Bottom { 2.0 } else { 0.5 });
        }
    }
}
