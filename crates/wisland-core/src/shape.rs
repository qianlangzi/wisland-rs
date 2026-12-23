use std::f32::consts::{FRAC_PI_2, PI};

use crate::spring::{clamp, lerp, smooth};

pub const K: f32 = 0.5523;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Top,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub const fn is_horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    pub const fn edge_corners(self) -> [bool; 4] {
        match self {
            Self::Top => [true, true, false, false],
            Self::Bottom => [false, false, true, true],
            Self::Left => [true, false, false, true],
            Self::Right => [false, true, true, false],
        }
    }

    pub(crate) fn map(self, line: f32, along: f32, depth: f32) -> PointF {
        match self {
            Self::Top => PointF::new(along, line + depth),
            Self::Bottom => PointF::new(along, line - depth),
            Self::Left => PointF::new(line + depth, along),
            Self::Right => PointF::new(line - depth, along),
        }
    }

    pub(crate) fn line(self, rect: RectF) -> f32 {
        match self {
            Self::Top => rect.y,
            Self::Bottom => rect.y + rect.h,
            Self::Left => rect.x,
            Self::Right => rect.x + rect.w,
        }
    }

    pub(crate) fn along(self, point: PointF) -> f32 {
        if self.is_horizontal() {
            point.x
        } else {
            point.y
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

impl PointF {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    fn mix(self, other: Self, amount: f32) -> Self {
        Self::new(lerp(self.x, other.x, amount), lerp(self.y, other.y, amount))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub fn center(self) -> PointF {
        PointF::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    MoveTo(PointF),
    LineTo(PointF),
    CubicTo(PointF, PointF, PointF),
    Close,
}

use PathCmd::{Close, CubicTo, LineTo, MoveTo};

pub fn body_path(rect: RectF, radii: [f32; 4]) -> Vec<PathCmd> {
    let RectF {
        x: left,
        y: top,
        w: width,
        h: height,
    } = rect;
    let right = left + width;
    let bottom = top + height;
    let [tl, tr, br, bl] = radii.map(|radius| clamp(radius, 0.0, width.min(height) / 2.0));
    let point = PointF::new;
    let mut path = Vec::with_capacity(10);
    path.push(MoveTo(point(left + tl, top)));
    path.push(LineTo(point(right - tr, top)));
    if tr != 0.0 {
        path.push(CubicTo(
            point(right - tr + tr * K, top),
            point(right, top + tr - tr * K),
            point(right, top + tr),
        ));
    }
    path.push(LineTo(point(right, bottom - br)));
    if br != 0.0 {
        path.push(CubicTo(
            point(right, bottom - br + br * K),
            point(right - br + br * K, bottom),
            point(right - br, bottom),
        ));
    }
    path.push(LineTo(point(left + bl, bottom)));
    if bl != 0.0 {
        path.push(CubicTo(
            point(left + bl - bl * K, bottom),
            point(left, bottom - bl + bl * K),
            point(left, bottom - bl),
        ));
    }
    path.push(LineTo(point(left, top + tl)));
    if tl != 0.0 {
        path.push(CubicTo(
            point(left, top + tl - tl * K),
            point(left + tl - tl * K, top),
            point(left + tl, top),
        ));
    }
    path.push(Close);
    path
}

pub fn anchored_path(rect: RectF, edge: Edge, fillet: f32, radius: f32) -> Vec<PathCmd> {
    anchored_contour(rect, edge, fillet, radius, None, None)
}

pub(crate) fn anchored_contour(
    rect: RectF,
    edge: Edge,
    fillet: f32,
    radius: f32,
    wave: Option<(f32, f32)>,
    poke: Option<(f32, f32)>,
) -> Vec<PathCmd> {
    let (length, depth) = if edge.is_horizontal() {
        (rect.w, rect.h)
    } else {
        (rect.h, rect.w)
    };
    let center = edge.along(rect.center());
    let (left, right) = (center - length / 2.0, center + length / 2.0);
    let map = |along, depth| edge.map(edge.line(rect), along, depth);
    let mut path = vec![
        MoveTo(map(left - fillet, -1.5)),
        LineTo(map(right + fillet, -1.5)),
        LineTo(map(right + fillet, 0.0)),
        CubicTo(
            map(right + fillet * (1.0 - K), 0.0),
            map(right, fillet * (1.0 - K)),
            map(right, fillet),
        ),
        LineTo(map(right, depth - radius)),
        CubicTo(
            map(right, depth - radius + radius * K),
            map(right - radius + radius * K, depth),
            map(right - radius, depth),
        ),
    ];
    let (start, end) = (right - radius, left + radius);
    let span = start - end;
    let (peak, time) = wave.unwrap_or_default();
    if (peak > 0.001 || poke.is_some()) && span > 4.0 {
        // Match island.py:1223-1237 + shape.py:148-169: radial normal weighting
        // concentrates the liquid wave in the central belly and fades smoothly
        // to zero before the corners (ny < 0.3).
        let amplitude = (peak * 1.5).clamp(0.0, 1.0) * 2.4;
        let half_depth = (depth * 0.5).max(1.0);
        let sample = |u: f32| {
            let ny = half_depth / (u - center).hypot(half_depth);
            let gate = ((ny - 0.26) / 0.08).clamp(0.0, 1.0);
            let gate = gate * gate * (3.0 - 2.0 * gate);
            let corner = ((start - u).min(u - end) / 16.0).clamp(0.0, 1.0);
            let corner = corner * corner * (3.0 - 2.0 * corner);
            // A moving indentation shares the music wave's smooth join to
            // both corners. Keep it shallow enough for the compact content.
            let dent = poke.map_or(0., |(pressure, offset)| {
                let distance = (u - center - offset * span * 0.5) / (length * 0.25);
                pressure * depth.min(48.) * 0.12 * (-0.5 * distance * distance).exp()
            });
            depth + corner * (amplitude * gate * ny.powi(3) * (u * 0.09 - time * 7.0).sin() - dent)
        };
        // ny <= 0.26 outside this interval, so the wave is exactly flat.
        // A single line replaces dozens of collinear Béziers on wide pills.
        let extent = if poke.is_some() {
            length
        } else {
            half_depth * 3.72 + 0.2
        };
        let first = start.min(center + extent);
        let last = end.max(center - extent);
        if first < start {
            path.push(LineTo(map(first, depth)));
        }
        let segments = ((first - last) / 4.0).ceil().max(1.) as usize;
        path.reserve(segments + 5);
        let step = (first - last) / segments as f32;
        let slope = |u: f32| (sample(u + 0.1) - sample(u - 0.1)) / 0.2;
        let mut a = first;
        let mut height = sample(a);
        let mut tangent = slope(a);
        for i in 1..=segments {
            let b = if i == segments {
                last
            } else {
                first - step * i as f32
            };
            let d = (a - b) / 3.0;
            let next_height = sample(b);
            let next_tangent = slope(b);
            path.push(CubicTo(
                map(a - d, height - d * tangent),
                map(b + d, next_height + d * next_tangent),
                map(b, next_height),
            ));
            (a, height, tangent) = (b, next_height, next_tangent);
        }
        if last > end {
            path.push(LineTo(map(end, depth)));
        }
    } else {
        path.push(LineTo(map(end, depth)));
    }
    path.extend([
        CubicTo(
            map(left + radius - radius * K, depth),
            map(left, depth - radius + radius * K),
            map(left, depth - radius),
        ),
        LineTo(map(left, fillet)),
        CubicTo(
            map(left, fillet * (1.0 - K)),
            map(left - fillet * (1.0 - K), 0.0),
            map(left - fillet, 0.0),
        ),
        Close,
    ]);
    path
}

pub fn body_points(rect: RectF, radii: [f32; 4], step: f32) -> Vec<PointF> {
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        5.0
    };
    let RectF {
        x: left,
        y: top,
        w: width,
        h: height,
    } = rect;
    let right = left + width;
    let bottom = top + height;
    let [tl, tr, br, bl] = radii.map(|radius| clamp(radius, 0.0, width.min(height) / 2.0));
    let point = PointF::new;
    let mut points = Vec::new();
    let sides = [
        (
            point(left + tl, top),
            point(right - tr, top),
            point(right - tr, top + tr),
            tr,
            -FRAC_PI_2,
        ),
        (
            point(right, top + tr),
            point(right, bottom - br),
            point(right - br, bottom - br),
            br,
            0.0,
        ),
        (
            point(right - br, bottom),
            point(left + bl, bottom),
            point(left + bl, bottom - bl),
            bl,
            FRAC_PI_2,
        ),
        (
            point(left, bottom - bl),
            point(left, top + tl),
            point(left + tl, top + tl),
            tl,
            PI,
        ),
    ];
    for (start, end, center, radius, angle) in sides {
        let count = (((end.x - start.x).hypot(end.y - start.y) / step) as usize).max(1);
        points.extend((0..count).map(|index| start.mix(end, index as f32 / count as f32)));
        if radius <= 0.01 {
            points.push(center);
        } else {
            let count = ((radius * FRAC_PI_2 / step) as usize).max(2);
            points.extend((0..count).map(|index| {
                let phase = angle + FRAC_PI_2 * index as f32 / count as f32;
                point(
                    center.x + radius * phase.cos(),
                    center.y + radius * phase.sin(),
                )
            }));
        }
    }
    points
}

pub type Wave<'a> = &'a dyn Fn(f32, f32, f32, f32) -> f32;

pub fn deform(
    points: &[PointF],
    cx: f32,
    cy: f32,
    vx: f32,
    vy: f32,
    half_extent: f32,
    wave: Option<Wave<'_>>,
) -> Vec<PointF> {
    let speed = vx.hypot(vy);
    let amount = clamp(speed / 2600.0, 0.0, 1.0);
    if amount < 0.004 && wave.is_none() {
        return points.to_vec();
    }
    let (dx, dy) = if speed > 1e-3 {
        (vx / speed, vy / speed)
    } else {
        (0.0, 0.0)
    };
    let lag = half_extent * 0.6 * amount;
    points
        .iter()
        .copied()
        .map(|PointF { mut x, mut y }| {
            let (rx, ry) = (x - cx, y - cy);
            let distance = rx.hypot(ry);
            let divisor = if distance == 0.0 { 1.0 } else { distance };
            let (nx, ny) = (rx / divisor, ry / divisor);
            if amount >= 0.004 {
                let dot = nx * dx + ny * dy;
                let tf = clamp((1.0 - dot) * 0.5, 0.0, 1.0);
                let along = rx * dx + ry * dy;
                let (perp_x, perp_y) = (rx - along * dx, ry - along * dy);
                let squeeze = 1.0 - 0.38 * amount * tf.powf(1.2);
                let push = -lag * tf.powf(1.6) + lag * 0.12 * (1.0 - tf).powi(2);
                x = cx + along * dx + perp_x * squeeze + dx * push;
                y = cy + along * dy + perp_y * squeeze + dy * push;
            }
            if let Some(wave) = wave {
                let displacement = wave(x, y, nx, ny);
                x += nx * displacement;
                y += ny * displacement;
            }
            PointF::new(x, y)
        })
        .collect()
}

pub fn poly_path(points: &[PointF]) -> Vec<PathCmd> {
    let count = points.len();
    if count < 3 {
        return Vec::new();
    }
    let mut path = Vec::with_capacity(count + 2);
    path.push(MoveTo(points[0]));
    for index in 0..count {
        let prev = points[(index + count - 1) % count];
        let start = points[index];
        let end = points[(index + 1) % count];
        let next = points[(index + 2) % count];
        path.push(CubicTo(
            PointF::new(
                start.x + (end.x - prev.x) / 6.0,
                start.y + (end.y - prev.y) / 6.0,
            ),
            PointF::new(
                end.x - (next.x - start.x) / 6.0,
                end.y - (next.y - start.y) / 6.0,
            ),
            end,
        ));
    }
    path.push(Close);
    path
}

#[allow(clippy::too_many_arguments)]
pub fn neck_path(
    edge: Edge,
    line: f32,
    center: f32,
    length: f32,
    gap: f32,
    stretch: f32,
    strength: f32,
    fillet: f32,
    corner: f32,
) -> Vec<PathCmd> {
    if strength <= 0.01 {
        return Vec::new();
    }
    let map = |along, depth| edge.map(line, along, depth);
    let stretch = clamp(stretch, 0.0, 1.0);
    let waist = lerp(
        length / 2.0,
        clamp(length * 0.035, 2.5, 7.0),
        stretch.sqrt(),
    );
    let waist = lerp(1.0, waist, strength);
    let edge_fillet = lerp(fillet, fillet * 0.75, stretch) * strength;
    let body_fillet = fillet * smooth(stretch * 3.0) * strength;
    let edge_width = waist + edge_fillet;
    let body_width = (waist + body_fillet).min(waist.max(length / 2.0 - corner * 0.5));
    let overlap = (corner + 3.0).min(8.0).max(fillet * (1.0 - stretch));
    let waist_depth = (gap * 0.5).max(edge_fillet);
    let body_depth = gap + 0.5;
    let side = |sign: f32| {
        let mut segments = vec![(
            map(
                center + sign * (waist + (edge_width - waist) * (1.0 - K)),
                0.0,
            ),
            map(center + sign * waist, waist_depth * (1.0 - K)),
            map(center + sign * waist, waist_depth),
        )];
        let mut end_width = waist;
        if body_depth > waist_depth + 0.5 {
            segments.push((
                map(
                    center + sign * waist,
                    waist_depth + (body_depth - waist_depth) * K,
                ),
                map(
                    center + sign * (body_width - (body_width - waist) * K),
                    body_depth,
                ),
                map(center + sign * body_width, body_depth),
            ));
            end_width = body_width;
        }
        (segments, map(center + sign * end_width, gap + overlap))
    };
    let (right, right_end) = side(1.0);
    let (left, left_end) = side(-1.0);
    let mut path = vec![
        MoveTo(map(center - edge_width, -1.5)),
        LineTo(map(center + edge_width, -1.5)),
        LineTo(map(center + edge_width, 0.0)),
    ];
    path.extend(
        right
            .into_iter()
            .map(|(first, second, end)| CubicTo(first, second, end)),
    );
    path.extend([
        LineTo(right_end),
        LineTo(left_end),
        LineTo(left.last().unwrap().2),
    ]);
    for (index, &(first, second, _)) in left.iter().enumerate().rev() {
        let end = if index == 0 {
            map(center - edge_width, 0.0)
        } else {
            left[index - 1].2
        };
        path.push(CubicTo(second, first, end));
    }
    path.push(Close);
    path
}

pub fn drip_path(edge: Edge, line: f32, center: f32, radius: f32) -> Vec<PathCmd> {
    if radius <= 0.4 {
        return Vec::new();
    }
    let map = |along, depth| edge.map(line, along, depth);
    let fillet = radius * 0.8;
    let right = center + radius;
    let left = center - radius;
    vec![
        MoveTo(map(left - fillet, -1.5)),
        LineTo(map(right + fillet, -1.5)),
        LineTo(map(right + fillet, 0.0)),
        CubicTo(
            map(right + fillet * (1.0 - K), 0.0),
            map(right, fillet * (1.0 - K)),
            map(right, fillet * 0.9),
        ),
        CubicTo(
            map(right, fillet + radius * 0.9),
            map(left, fillet + radius * 0.9),
            map(left, fillet * 0.9),
        ),
        CubicTo(
            map(left, fillet * (1.0 - K)),
            map(left - fillet * (1.0 - K), 0.0),
            map(left - fillet, 0.0),
        ),
        Close,
    ]
}

/// Flattens one contour. A closing edge is implicit in the returned polygon.
pub fn flatten_path(cmds: &[PathCmd], tolerance: f32) -> Vec<PointF> {
    let tolerance = if tolerance.is_finite() && tolerance > 0.0 {
        tolerance
    } else {
        0.25
    };
    let mut points = Vec::new();
    for &cmd in cmds {
        match cmd {
            MoveTo(point) | LineTo(point) => points.push(point),
            CubicTo(first, second, end) => {
                if let Some(&start) = points.last() {
                    flatten_cubic(
                        &mut points,
                        [start, first, second, end],
                        tolerance * tolerance,
                        0,
                    );
                }
            }
            Close => break,
        }
    }
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    points
}

fn flatten_cubic(
    points: &mut Vec<PointF>,
    [start, first, second, end]: [PointF; 4],
    tolerance_sq: f32,
    depth: u8,
) {
    if depth == 16
        || (line_distance_sq(first, start, end) <= tolerance_sq
            && line_distance_sq(second, start, end) <= tolerance_sq)
    {
        points.push(end);
        return;
    }
    let start_first = start.mix(first, 0.5);
    let first_second = first.mix(second, 0.5);
    let second_end = second.mix(end, 0.5);
    let left = start_first.mix(first_second, 0.5);
    let right = first_second.mix(second_end, 0.5);
    let middle = left.mix(right, 0.5);
    flatten_cubic(
        points,
        [start, start_first, left, middle],
        tolerance_sq,
        depth + 1,
    );
    flatten_cubic(
        points,
        [middle, right, second_end, end],
        tolerance_sq,
        depth + 1,
    );
}

fn line_distance_sq(point: PointF, start: PointF, end: PointF) -> f32 {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let length_sq = dx * dx + dy * dy;
    let progress = if length_sq == 0.0 {
        0.0
    } else {
        clamp(
            ((point.x - start.x) * dx + (point.y - start.y) * dy) / length_sq,
            0.0,
            1.0,
        )
    };
    let near = start.mix(end, progress);
    (point.x - near.x).powi(2) + (point.y - near.y).powi(2)
}

pub fn point_in_polygon(point: PointF, poly: &[PointF]) -> bool {
    if poly.len() < 3 || !point.x.is_finite() || !point.y.is_finite() {
        return false;
    }
    let mut inside = false;
    let mut prev = poly[poly.len() - 1];
    for &next in poly {
        if line_distance_sq(point, prev, next) <= 1e-10 {
            return true;
        }
        if (prev.y > point.y) != (next.y > point.y)
            && point.x < prev.x + (point.y - prev.y) * (next.x - prev.x) / (next.y - prev.y)
        {
            inside = !inside;
        }
        prev = next;
    }
    inside
}

#[cfg(test)]
mod music_wave_tests {
    use super::*;
    #[test]
    fn only_free_edge_moves_with_audio_and_silence_preserves_the_original_contour() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let (w, h) = if edge.is_horizontal() {
                (334., 36.)
            } else {
                (58., 150.)
            };
            let rect = RectF {
                x: 13.,
                y: 23.,
                w,
                h,
            };
            let original = anchored_path(rect, edge, 13., 16.);
            let wave = |level, t| anchored_contour(rect, edge, 13., 16., Some((level, t)), None);
            assert_eq!(original, wave(0., 0.));
            let moving = wave(0.9, 1.);
            assert_ne!(moving, wave(0.9, 1.2));
            assert_eq!(original[..6], moving[..6]);
            assert_eq!(original[7..], moving[moving.len() - 4..]);
            let flat = flatten_path(&moving, 0.05);
            let depth = if edge.is_horizontal() { h } else { w };
            let far = flat
                .iter()
                .map(|p| if edge.is_horizontal() { p.y } else { p.x })
                .map(|v| (v - edge.line(rect)).abs())
                .fold(0f32, f32::max);
            assert!(far > depth + 1. && far <= depth + 2.5);
        }
    }
}
