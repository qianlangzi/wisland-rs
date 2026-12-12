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
}

impl Placement {
    pub fn update_work_area(&mut self, work: RectF, geometry: &mut IslandGeometry) -> bool {
        if self.work == work {
            return false;
        }
        self.work = work;
        geometry.change_work_area(work, PointF::new(geometry.cx.x, geometry.cy.x));
        geometry.snap_to(geometry.edge);
        true
    }

    pub fn adjust_for_blockers(
        &self,
        window: &IslandWindow,
        geometry: &mut IslandGeometry,
        fraction: f32,
        avoid: bool,
    ) -> bool {
        let body = RectF {
            x: geometry.cx.x - geometry.w.x / 2.0,
            y: geometry.cy.x - geometry.h.x / 2.0,
            w: geometry.w.x,
            h: geometry.h.x,
        };
        let (start, span, half, target) = if geometry.edge.is_horizontal() {
            (
                self.work.x,
                self.work.w,
                geometry.w.target / 2.0 + 19.0,
                geometry.cx.target,
            )
        } else {
            (
                self.work.y,
                self.work.h,
                geometry.h.target / 2.0 + 19.0,
                geometry.cy.target,
            )
        };
        let preferred = start + span * fraction.clamp(0.0, 1.0);
        let rects = if avoid {
            wisland_win32::foreign_topmost_blockers(window.hwnd(), self.dpi)
        } else {
            Vec::new()
        };
        let spans: Vec<_> = rects
            .into_iter()
            .filter_map(|blocker| {
                if geometry.edge.is_horizontal() {
                    (blocker.y < body.y + body.h && blocker.y + blocker.h > body.y)
                        .then_some((blocker.x, blocker.x + blocker.w))
                } else {
                    (blocker.x < body.x + body.w && blocker.x + blocker.w > body.x)
                        .then_some((blocker.y, blocker.y + blocker.h))
                }
            })
            .collect();
        if let Some(center) =
            wisland_win32::nearest_free_center(preferred, half, start, start + span, &spans, 8.0)
            && (center - target).abs() >= 3.0
        {
            geometry.slide_to(center);
            return true;
        }
        false
    }
    pub fn new(work: RectF, dpi: f32) -> Self {
        Self {
            work,
            dpi,
            origin: (0, 0),
            display_name: None,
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

    pub fn finish_drag(&self, geometry: &mut IslandGeometry, config: &mut Config, path: &Path) {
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
            // Release before the spring has had time to catch up.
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
