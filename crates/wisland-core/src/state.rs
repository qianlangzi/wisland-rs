use crate::shape::{
    Edge, PathCmd, PointF, RectF, anchored_contour, body_path, body_points, deform, drip_path,
    flatten_path, neck_path, point_in_polygon, poly_path,
};
use crate::spring::{Spring, clamp, lerp, smooth};
use crate::theme::MotionMode;

pub const WIN_W: f32 = 900.0;
pub const WIN_H: f32 = 680.0;
pub const EXP_W: f32 = 640.0;
pub const PAD: f32 = 12.0;
pub const NAV_H: f32 = 36.0;
pub const FILLET: f32 = 13.0;
pub const MINI_LENGTH: f32 = 44.0;
pub const MINI_DEPTH: f32 = 10.0;
pub const BREAK: f32 = 64.0;
pub const JOIN: f32 = 30.0;
pub const EDGE_MARGIN: f32 = 6.0;
pub const BREATH_STOPS: [(f32, f32); 6] = [
    (0.00, 1.00),
    (0.07, 0.92),
    (0.17, 0.55),
    (0.30, 0.26),
    (0.52, 0.09),
    (1.00, 0.00),
];
pub const BREATH_BAND: (f32, f32, f32) = (0.55, 10.0, 34.0);

const EDGES: [Edge; 4] = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IslandMode {
    #[default]
    Anchored,
    Dragging,
    Snapping,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IslandPaths {
    pub body: Vec<PathCmd>,
    pub neck: Option<Vec<PathCmd>>,
    pub drip: Option<Vec<PathCmd>>,
}

impl IslandPaths {
    /// Conservative bounds including the liquid bridge, droplets and Bézier control points.
    pub fn bounds(&self, mut bounds: RectF) -> RectF {
        let (mut right, mut bottom) = (bounds.x + bounds.w, bounds.y + bounds.h);
        let mut include = |point: PointF| {
            bounds.x = bounds.x.min(point.x);
            bounds.y = bounds.y.min(point.y);
            right = right.max(point.x);
            bottom = bottom.max(point.y);
        };
        for command in self
            .body
            .iter()
            .chain(self.neck.iter().flatten())
            .chain(self.drip.iter().flatten())
        {
            match *command {
                PathCmd::MoveTo(p) | PathCmd::LineTo(p) => include(p),
                PathCmd::CubicTo(a, b, p) => {
                    include(a);
                    include(b);
                    include(p);
                }
                PathCmd::Close => {}
            }
        }
        bounds.w = right - bounds.x;
        bounds.h = bottom - bounds.y;
        bounds
    }
}

#[derive(Clone, Debug)]
pub struct IslandGeometry {
    pub cx: Spring,
    pub cy: Spring,
    pub w: Spring,
    pub h: Spring,
    pub radius: Spring,
    pub neck_strength: Spring,
    pub drip_r: Spring,
    pub breath_alpha: Spring,
    pub poke: Spring,
    poke_offset: Spring,
    pub edge: Edge,
    pub expanded: bool,
    pub mode: IslandMode,
    pub motion_mode: MotionMode,
    pub music_wave: Option<(f32,f32)>,
    // Size constraints only affect the drawn position. Preserve the requested
    // coordinate through overshoot, expansion and return to compact mode.
    along: Spring,
    // Only the outline trails the pointer. Hit testing and window placement
    // use the sampled center, independently of display refresh rate.
    drag_trail: Option<[Spring; 2]>,
    bounds: RectF,
    compact_size: (f32, f32),
    layout_scale: f32,
    neck_edge: Option<Edge>,
    drip_origin: Option<(Edge, f32, f32)>,
}

impl Default for IslandGeometry {
    fn default() -> Self {
        Self::new(
            RectF {
                x: 0.0,
                y: 0.0,
                w: WIN_W,
                h: WIN_H,
            },
            Edge::Top,
            0.5,
            160.0,
            36.0,
        )
    }
}

impl IslandGeometry {
    /// Creates an anchored island in logical coordinates shared by the bounds,
    /// interaction points, and returned paths. `position` is the along-edge fraction.
    pub fn new(bounds: RectF, edge: Edge, position: f32, width: f32, height: f32) -> Self {
        let along_span = if edge.is_horizontal() {
            bounds.w
        } else {
            bounds.h
        };
        let along_start = if edge.is_horizontal() {
            bounds.x
        } else {
            bounds.y
        };
        let along = along_start + along_span * clamp(position, 0.0, 1.0);
        let requested = along;
        let along = clamp_along(bounds, edge, along, width, height);
        let depth = if edge.is_horizontal() { height } else { width };
        let center = edge.map(edge.line(bounds), along, depth / 2.0);
        Self {
            cx: Spring::new(center.x, 900.0, 0.78, 0.2),
            cy: Spring::new(center.y, 900.0, 0.78, 0.2),
            w: Spring::new(width, 300.0, 0.62, 0.2),
            h: Spring::new(height, 300.0, 0.62, 0.2),
            radius: Spring::new(base_radius(width, height), 300.0, 0.62, 0.2),
            neck_strength: Spring::new(1.0, 520.0, 1.0, 0.01),
            drip_r: Spring::new(0.0, 160.0, 0.45, 0.05),
            breath_alpha: Spring::default(),
            poke: Spring::new(0., 260., 0.75, 0.002),
            poke_offset: Spring::new(0., 460., 0.9, 0.002),
            edge,
            expanded: false,
            mode: IslandMode::Anchored,
            motion_mode: MotionMode::Full,
            music_wave: None,
            along: Spring::new(requested, 280., 0.9, 0.1),
            drag_trail: None,
            bounds,
            compact_size: (width, height),
            layout_scale: 1.0,
            neck_edge: Some(edge),
            drip_origin: None,
        }
    }

    pub fn set_layout_scale(&mut self, scale: f32) {
        self.layout_scale = scale;
    }

    pub fn set_compact_size(&mut self, width: f32, height: f32) {
        self.compact_size = (width, height);
        if !self.expanded {
            self.set_expanded(false, 0.0);
        }
    }

    pub fn set_expanded(&mut self, expanded: bool, content_height: f32) {
        self.expanded = expanded;
        if expanded {
            self.poke.snap(0.);
        }
        let (width, height) = if expanded {
            (
                EXP_W * self.layout_scale,
                PAD - 2.0 + NAV_H + 8.0 + content_height + PAD,
            )
        } else {
            self.compact_size
        };
        self.w.to(width, None, None);
        self.h.to(height, None, None);
        self.radius.to(base_radius(width, height), None, None);
        if self.mode == IslandMode::Snapping {
            self.snap_to_at(self.edge, PointF::new(self.cx.target, self.cy.target));
        }
    }

    pub fn poke_at(&mut self, point: PointF, strength: f32) {
        let length = if self.edge.is_horizontal() { self.w.x } else { self.h.x };
        let delta = self.edge.along(point) - self.edge.along(self.rect().center());
        let offset = (2. * delta / length.max(1.)).clamp(-1., 1.);
        if self.poke.x == 0. {
            self.poke_offset.snap(offset);
        } else {
            self.poke_offset.to(offset, None, None);
        }
        self.poke_to(strength);
    }

    pub fn poke_to(&mut self, strength: f32) {
        if self.expanded || self.mode != IslandMode::Anchored || self.motion_mode == MotionMode::Quiet {
            self.poke.snap(0.);
            return;
        }
        let target = strength.clamp(0., 1.);
        if target == 0. {
            self.poke.to(0., Some(300.), Some(0.22));
        } else if (target - self.poke.target).abs() > 0.01 {
            self.poke.to(target, Some(260.), Some(0.75));
        }
    }

    pub fn begin_drag(&mut self) {
        self.poke.snap(0.);
        self.along.snap(self.edge.along(self.rect().center()));
        self.mode = IslandMode::Dragging;
        self.reset_drag_trail();
        self.drag_to(PointF::new(self.cx.x, self.cy.x));
    }

    fn reset_drag_trail(&mut self) {
        self.drag_trail = (self.motion_mode != MotionMode::Quiet).then(|| {
            [self.cx.x, self.cy.x].map(|x| Spring::new(x, 900., 0.78, 0.2))
        });
    }

    pub fn drag_to(&mut self, center: PointF) {
        if let Some([x, y]) = &mut self.drag_trail {
            x.to(center.x, None, None);
            y.to(center.y, None, None);
        }
        self.cx.snap(center.x);
        self.cy.snap(center.y);
    }

    pub fn change_work_area(&mut self, bounds: RectF, center: PointF) {
        self.bounds = bounds;
        self.cx.snap(center.x);
        self.cy.snap(center.y);
        if self.mode == IslandMode::Dragging {
            self.reset_drag_trail();
        }
        self.neck_edge = None;
        self.neck_strength.snap(0.0);
        self.drip_origin = None;
        self.drip_r.snap(0.0);
    }

    /// Expresses the current animation in the rendering window's coordinate system.
    pub fn relative_to(&self, origin: PointF) -> Self {
        let mut local = self.clone();
        local.bounds.x -= origin.x;
        local.bounds.y -= origin.y;
        local.along.x -= self.edge.along(origin);
        local.along.target -= self.edge.along(origin);
        local.cx.x -= origin.x;
        local.cx.target -= origin.x;
        local.cy.x -= origin.y;
        local.cy.target -= origin.y;
        if let Some((edge, line, along)) = &mut local.drip_origin {
            let (normal, tangent) = if edge.is_horizontal() {
                (origin.y, origin.x)
            } else {
                (origin.x, origin.y)
            };
            *line -= normal;
            *along -= tangent;
        }
        local
    }

    pub fn end_drag(&mut self) {
        let center = PointF::new(self.cx.target, self.cy.target);
        let rect = RectF {
            x: center.x - self.w.x / 2.0,
            y: center.y - self.h.x / 2.0,
            ..self.rect()
        };
        let weight =
            |edge: Edge| self.gap(edge, rect) * if edge.is_horizontal() { 1.0 } else { 1.35 };
        let edge = EDGES
            .into_iter()
            .min_by(|&lhs, &rhs| weight(lhs).total_cmp(&weight(rhs)))
            .unwrap();
        // Give the midpoint a small magnetic snap zone.
        let middle = edge.along(self.bounds.center());
        let mut center = center;
        if (edge.along(center) - middle).abs() <= 12.0 {
            if edge.is_horizontal() {
                center.x = middle;
            } else {
                center.y = middle;
            }
        }
        self.snap_to_at(edge, center);
    }

    pub fn snap_to(&mut self, edge: Edge) {
        let center = PointF::new(self.cx.x, self.cy.x);
        self.snap_to_at(edge, center);
    }

    pub fn anchor_target(&self) -> f32 {
        self.along.target
    }

    /// Keep a lateral correction anchored. Entering Snapping would disable
    /// mini mode, change the viewport and invalidate the collision calculation.
    pub fn slide_to(&mut self, along: f32) {
        if self.motion_mode == MotionMode::Quiet {
            self.along.snap(along);
        } else {
            self.along.to(along, None, None);
        }
    }

    pub fn update_anchored_bounds(&mut self, bounds: RectF, fraction: f32) {
        self.bounds = bounds;
        let position = if self.edge.is_horizontal() {
            bounds.x + bounds.w * fraction
        } else {
            bounds.y + bounds.h * fraction
        };
        self.along.snap(position);
        self.align_anchored();
    }

    fn snap_to_at(&mut self, edge: Edge, center: PointF) {
        if self.neck_edge.is_some_and(|current| current != edge) {
            self.break_neck();
        }
        self.edge = edge;
        self.poke.snap(0.);
        self.mode = IslandMode::Snapping;
        self.drag_trail = None;
        self.along.snap(edge.along(center));
        let along = clamp_along(
            self.bounds,
            edge,
            edge.along(center),
            self.w.target,
            self.h.target,
        );
        let depth = if edge.is_horizontal() {
            self.h.target
        } else {
            self.w.target
        };
        let target = edge.map(edge.line(self.bounds), along, depth / 2.0);
        let (x_tune, y_tune) = if edge.is_horizontal() {
            ((240.0, 0.74), (300.0, 0.38))
        } else {
            ((300.0, 0.38), (240.0, 0.74))
        };
        self.cx.to(target.x, Some(x_tune.0), Some(x_tune.1));
        self.cy.to(target.y, Some(y_tune.0), Some(y_tune.1));
    }

    pub fn step(&mut self, dt: f32) -> bool {
        for spring in [
            &mut self.cx,
            &mut self.cy,
            &mut self.w,
            &mut self.h,
            &mut self.radius,
            &mut self.neck_strength,
            &mut self.drip_r,
            &mut self.breath_alpha,
            &mut self.poke,
            &mut self.poke_offset,
        ] {
            spring.step(dt);
            if spring.is_at_rest() {
                spring.snap(spring.target);
            }
        }
        if self.drip_r.is_at_rest() {
            self.drip_origin = None;
        }
        match self.mode {
            IslandMode::Anchored => {
                self.along.step(dt);
                if self.along.is_at_rest() {
                    self.along.snap(self.along.target);
                }
                self.align_anchored();
            }
            IslandMode::Dragging => {
                let body = self.rect();
                if self
                    .neck_edge
                    .is_some_and(|edge| self.gap(edge, body) > BREAK)
                {
                    self.break_neck();
                }
                if self.neck_edge.is_none() {
                    let edge = EDGES
                        .into_iter()
                        .min_by(|&lhs, &rhs| self.gap(lhs, body).total_cmp(&self.gap(rhs, body)))
                        .unwrap();
                    if self.gap(edge, body) < JOIN {
                        self.join_neck(edge);
                    }
                }
            }
            IslandMode::Snapping => {
                if self.neck_edge.is_none() && self.gap(self.edge, self.rect()) < JOIN {
                    self.join_neck(self.edge);
                }
                if self.cx.is_at_rest() && self.cy.is_at_rest() {
                    self.mode = IslandMode::Anchored;
                    self.align_anchored();
                }
            }
        }
        let trail_moving = self.drag_trail.as_mut().is_some_and(|trail| {
            for spring in trail.iter_mut() {
                spring.step(dt);
            }
            trail.iter().any(|spring| !spring.is_at_rest())
        });
        if trail_moving {
            return true;
        }
        [
            self.along,
            self.cx,
            self.cy,
            self.w,
            self.h,
            self.radius,
            self.neck_strength,
            self.drip_r,
            self.breath_alpha,
            self.poke,
            self.poke_offset,
        ]
        .iter()
        .any(|spring| !spring.is_at_rest())
    }

    /// Keep layout springs independent of the distortion so a stationary
    /// pointer doesn't feed the animated bounds back into its own hover target.
    pub fn body_rect(&self) -> RectF {
        let mut body = self.rect();
        if self.poke.x != 0. && self.mode == IslandMode::Anchored
            && !self.expanded && self.motion_mode != MotionMode::Quiet
        {
            let pressure = self.poke.x.clamp(-0.5, 1.2);
            let along = self.edge.along(body.center());
            let line = self.edge.line(body);
            let (length, depth) = if self.edge.is_horizontal() {
                (&mut body.w, &mut body.h)
            } else {
                (&mut body.h, &mut body.w)
            };
            *length *= 1. + 0.05 * pressure;
            *depth *= 1. - 0.16 * pressure;
            let center = self.edge.map(line, along, *depth / 2.);
            body.x = center.x - body.w / 2.;
            body.y = center.y - body.h / 2.;
        }
        body
    }

    pub fn build_paths(&self) -> IslandPaths {
        let mut body = self.body_rect();
        if self.mode == IslandMode::Snapping {
            let squash = (-self.gap(self.edge, body)).max(0.0);
            if squash > 0.0 {
                let along = self.edge.along(body.center());
                if self.edge.is_horizontal() {
                    body.h = (body.h * 0.62).max(body.h - squash);
                    body.w += squash * 1.1;
                } else {
                    body.w = (body.w * 0.62).max(body.w - squash);
                    body.h += squash * 1.1;
                }
                let depth = if self.edge.is_horizontal() {
                    body.h
                } else {
                    body.w
                };
                let center = self
                    .edge
                    .map(self.edge.line(self.bounds), along, depth / 2.0);
                body.x = center.x - body.w / 2.0;
                body.y = center.y - body.h / 2.0;
            }
        }
        let radius = clamp(self.radius.x, 0.0, base_radius(body.w, body.h));
        let depth = if self.edge.is_horizontal() {
            body.h
        } else {
            body.w
        };
        let fillet = FILLET.min((depth - radius).max(0.0));
        let mut radii = [radius; 4];
        let mut neck = None;
        let body_path = if self.mode == IslandMode::Anchored {
            let wave=self.music_wave.filter(|_|!self.expanded && self.motion_mode!=MotionMode::Quiet && depth>MINI_DEPTH+4.);
            let poke = (!self.expanded && self.motion_mode != MotionMode::Quiet
                && self.poke.x.abs() > 0.002)
                .then_some((self.poke.x.clamp(-0.5, 1.2), self.poke_offset.x));
            anchored_contour(body, self.edge, fillet, radius, wave, poke)
        } else {
            if let Some(edge) = self.neck_edge {
                let gap = self.gap(edge, body).max(0.0);
                let stretch = clamp(gap / BREAK, 0.0, 1.0);
                let strength = clamp(self.neck_strength.x, 0.0, 1.0);
                let corner = lerp(radius, radius * smooth(stretch * 1.8), strength);
                radii = edge
                    .edge_corners()
                    .map(|attached| if attached { corner } else { radius });
                let length = if edge.is_horizontal() { body.w } else { body.h };
                let path = neck_path(
                    edge,
                    edge.line(self.bounds),
                    edge.along(body.center()),
                    length,
                    gap,
                    stretch,
                    strength,
                    fillet,
                    corner,
                );
                neck = (!path.is_empty()).then_some(path);
            }
            // Avoid squeezing an edge-attached body away from its neck fillet.
            let separated = self
                .neck_edge
                .is_none_or(|edge| self.gap(edge, body) > 4.0);
            let (vx, vy) = match &self.drag_trail {
                Some([x, y]) => (x.v, y.v),
                None => (self.cx.v, self.cy.v),
            };
            if separated
                && self.motion_mode != MotionMode::Quiet
                && vx.hypot(vy) > 30.0
            {
                let center = body.center();
                let points = body_points(body, radii, 4.0);
                let half_extent = body.w.min(body.h) / 2.0 + 12.0;
                poly_path(&deform(
                    &points,
                    center.x,
                    center.y,
                    vx,
                    vy,
                    half_extent,
                    None,
                ))
            } else {
                body_path(body, radii)
            }
        };
        let drip = self.drip_origin.and_then(|(edge, line, center)| {
            let path = drip_path(edge, line, center, self.drip_r.x);
            (!path.is_empty()).then_some(path)
        });
        IslandPaths {
            body: body_path,
            neck,
            drip,
        }
    }

    pub fn hit_test(&self, logical_pt: PointF) -> bool {
        let paths = self.build_paths();
        std::iter::once(paths.body)
            .chain(paths.neck)
            .chain(paths.drip)
            .any(|path| point_in_polygon(logical_pt, &flatten_path(&path, 0.25)))
    }

    fn rect(&self) -> RectF {
        let width = self.w.x.max(1.0);
        let height = self.h.x.max(1.0);
        RectF {
            x: self.cx.x - width / 2.0,
            y: self.cy.x - height / 2.0,
            w: width,
            h: height,
        }
    }

    fn gap(&self, edge: Edge, body: RectF) -> f32 {
        let difference = edge.line(body) - edge.line(self.bounds);
        match edge {
            Edge::Top | Edge::Left => difference,
            Edge::Bottom | Edge::Right => -difference,
        }
    }

    fn align_anchored(&mut self) {
        let body = self.rect();
        let along = clamp_along(
            self.bounds,
            self.edge,
            self.along.x,
            body.w,
            body.h,
        );
        let depth = if self.edge.is_horizontal() {
            body.h
        } else {
            body.w
        };
        let center = self
            .edge
            .map(self.edge.line(self.bounds), along, depth / 2.0);
        self.cx.snap(center.x);
        self.cy.snap(center.y);
        self.neck_edge = Some(self.edge);
        self.neck_strength.snap(1.0);
    }

    fn break_neck(&mut self) {
        if let Some(edge) = self.neck_edge.take() {
            self.drip_origin = Some((
                edge,
                edge.line(self.bounds),
                edge.along(self.rect().center()),
            ));
            self.drip_r.snap(7.5);
            self.drip_r.to(0.0, None, None);
            self.neck_strength.snap(0.0);
        }
    }

    fn join_neck(&mut self, edge: Edge) {
        self.neck_edge = Some(edge);
        self.neck_strength.to(1.0, None, None);
    }
}

fn base_radius(width: f32, height: f32) -> f32 {
    (width / 2.0).min(height / 2.0).min(30.0)
}

fn clamp_along(bounds: RectF, edge: Edge, along: f32, width: f32, height: f32) -> f32 {
    let (start, span, length) = if edge.is_horizontal() {
        (bounds.x, bounds.w, width)
    } else {
        (bounds.y, bounds.h, height)
    };
    let inset = (length / 2.0 + FILLET + EDGE_MARGIN).min(span / 2.0);
    clamp(along, start + inset, start + span - inset)
}
