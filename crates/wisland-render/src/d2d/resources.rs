use std::cell::RefCell;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
    D2D1_COLOR_SPACE_SRGB, D2D1_COMBINE_MODE_UNION, D2D1_EXTEND_MODE_CLAMP,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, ID2D1Device,
    ID2D1DeviceContext, ID2D1Factory1, ID2D1GradientStopCollection1, ID2D1LinearGradientBrush,
    ID2D1PathGeometry, ID2D1RadialGradientBrush, ID2D1SolidColorBrush,
};
use windows::core::Interface;
use wisland_core::shape::{PathCmd, RectF};
use wisland_core::state::IslandPaths;

use crate::compact::TextFormats;

pub fn blur_backdrop(pixels: &[u8], width: usize, height: usize, dpi_scale: f32) -> Vec<u8> {
    let Some(len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        return Vec::new();
    };
    if len == 0 || pixels.len() < len {
        return Vec::new();
    }
    crate::layered::blur(&pixels[..len], width, height, 96.0 * dpi_scale.max(0.5))
}

thread_local! {
    static SOLID_BRUSH: RefCell<Option<(usize, ID2D1SolidColorBrush)>> = const { RefCell::new(None) };
}

pub(crate) fn solid_brush(
    ctx: &ID2D1DeviceContext,
    color: &D2D1_COLOR_F,
) -> Option<ID2D1SolidColorBrush> {
    let key = ctx.as_raw() as usize;
    SOLID_BRUSH.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((cached_key, brush)) = guard.as_ref()
            && *cached_key == key
        {
            unsafe { brush.SetColor(color) };
            return Some(brush.clone());
        }
        let brush = unsafe { ctx.CreateSolidColorBrush(color, None).ok()? };
        *guard = Some((key, brush.clone()));
        Some(brush)
    })
}

pub(super) fn clear_solid_brush_for(key: usize) {
    SOLID_BRUSH.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.as_ref().is_some_and(|(k, _)| *k == key) {
            *guard = None;
        }
    });
}

pub(super) fn damage_rect(r: RectF, dx: f32, dy: f32, w: u32, h: u32) -> Option<RECT> {
    let rect = RECT {
        left: (r.x * dx).floor().max(0.) as i32,
        top: (r.y * dy).floor().max(0.) as i32,
        right: ((r.x + r.w) * dx).ceil().min(w as f32) as i32,
        bottom: ((r.y + r.h) * dy).ceil().min(h as f32) as i32,
    };
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

pub(super) fn build_contours(factory: &ID2D1Factory1, paths: &IslandPaths) -> Vec<ID2D1PathGeometry> {
    let mut geoms: Vec<ID2D1PathGeometry> = Vec::with_capacity(2);
    let body_g = build_d2d_path(factory, &paths.body, (0.0, 0.0));
    let neck_g = paths
        .neck
        .as_deref()
        .and_then(|p| build_d2d_path(factory, p, (0.0, 0.0)));
    if let Some(unified) = combine_union(factory, body_g, neck_g) {
        geoms.push(unified);
    }
    if let Some(drip) = &paths.drip {
        if let Some(g) = build_d2d_path(factory, drip, (0.0, 0.0)) {
            geoms.push(g);
        }
    }
    geoms
}

pub(crate) fn build_d2d_path(
    factory: &ID2D1Factory1,
    cmds: &[PathCmd],
    offset: (f32, f32),
) -> Option<ID2D1PathGeometry> {
    if cmds.is_empty() {
        return None;
    }
    let geom = unsafe { factory.CreatePathGeometry().ok()? };
    let sink = unsafe { geom.Open().ok()? };
    let (ox, oy) = offset;
    let mut open = false;
    unsafe {
        for &cmd in cmds {
            match cmd {
                PathCmd::MoveTo(p) => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    sink.BeginFigure(
                        D2D_POINT_2F {
                            x: p.x + ox,
                            y: p.y + oy,
                        },
                        D2D1_FIGURE_BEGIN_FILLED,
                    );
                    open = true;
                }
                PathCmd::LineTo(p) => {
                    if open {
                        sink.AddLine(D2D_POINT_2F {
                            x: p.x + ox,
                            y: p.y + oy,
                        });
                    }
                }
                PathCmd::CubicTo(c1, c2, to) => {
                    if open {
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: D2D_POINT_2F {
                                x: c1.x + ox,
                                y: c1.y + oy,
                            },
                            point2: D2D_POINT_2F {
                                x: c2.x + ox,
                                y: c2.y + oy,
                            },
                            point3: D2D_POINT_2F {
                                x: to.x + ox,
                                y: to.y + oy,
                            },
                        });
                    }
                }
                PathCmd::Close => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        open = false;
                    }
                }
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close().ok()?;
    }
    Some(geom.into())
}

fn combine_union(
    factory: &ID2D1Factory1,
    a: Option<ID2D1PathGeometry>,
    b: Option<ID2D1PathGeometry>,
) -> Option<ID2D1PathGeometry> {
    match (a, b) {
        (Some(ga), Some(gb)) => {
            let out = unsafe { factory.CreatePathGeometry().ok()? };
            let sink = unsafe { out.Open().ok()? };
            let ok = unsafe {
                ga.CombineWithGeometry(&gb, D2D1_COMBINE_MODE_UNION, None, 0.25, &sink)
                    .is_ok()
                    && sink.Close().is_ok()
            };
            if ok { Some(out.into()) } else { Some(ga) }
        }
        (Some(ga), None) => Some(ga),
        (None, Some(gb)) => Some(gb),
        (None, None) => None,
    }
}

#[derive(Default)]
pub(crate) struct GradientCache {
    device: Option<ID2D1Device>,
    entries: Vec<(Vec<D2D1_GRADIENT_STOP>, ID2D1GradientStopCollection1)>,
}

// Collections own GPU textures. Share them across main/popup contexts using
// the same device, and release all COM references before the UI thread exits.
pub(crate) fn gradient_stops(
    formats: &TextFormats,
    ctx: &ID2D1DeviceContext,
    stops: &[D2D1_GRADIENT_STOP],
) -> Option<(ID2D1GradientStopCollection1, f32)> {
    let device = unsafe { ctx.GetDevice().ok()? };
    let opacity = stops.iter().map(|s| s.color.a).fold(0.0_f32, f32::max);
    if opacity <= 0.0 {
        return None;
    }
    let mut cache = formats.gradients.borrow_mut();
    if cache.device.as_ref() != Some(&device) {
        cache.entries.clear();
        cache.device = Some(device);
    }
    let hit = cache.entries.iter().position(|(key, _)| {
        key.len() == stops.len()
            && key.iter().zip(stops).all(|(a, b)| {
                a.position == b.position
                    && a.color.r == b.color.r
                    && a.color.g == b.color.g
                    && a.color.b == b.color.b
                    && (a.color.a * opacity - b.color.a).abs() < 0.00001
            })
    });
    if let Some(i) = hit {
        let texture = cache.entries[i].1.clone();
        cache.entries[i..].rotate_left(1);
        return Some((texture, opacity));
    }
    let mut normalized = stops.to_vec();
    for stop in &mut normalized {
        stop.color.a /= opacity;
    }
    let collection = unsafe {
        ctx.CreateGradientStopCollection(
            &normalized,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        )
        .ok()?
    };
    if cache.entries.len() == 32 {
        cache.entries.remove(0);
    }
    cache.entries.push((normalized, collection.clone()));
    Some((collection, opacity))
}

pub(super) unsafe fn make_linear_gradient(
    formats: &TextFormats,
    ctx: &ID2D1DeviceContext,
    stops: &[D2D1_GRADIENT_STOP],
    start: D2D_POINT_2F,
    end: D2D_POINT_2F,
) -> Option<ID2D1LinearGradientBrush> {
    let (sc, opacity) = gradient_stops(formats, ctx, stops)?;
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: start,
        endPoint: end,
    };
    unsafe {
        let brush = ctx.CreateLinearGradientBrush(&props, None, &sc).ok()?;
        brush.SetOpacity(opacity);
        Some(brush)
    }
}

pub(crate) unsafe fn make_radial_gradient(
    formats: &TextFormats,
    ctx: &ID2D1DeviceContext,
    stops: &[D2D1_GRADIENT_STOP],
    center: D2D_POINT_2F,
    radius: f32,
) -> Option<ID2D1RadialGradientBrush> {
    let (sc, opacity) = gradient_stops(formats, ctx, stops)?;
    let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
        center,
        gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        let brush = ctx.CreateRadialGradientBrush(&props, None, &sc).ok()?;
        brush.SetOpacity(opacity);
        Some(brush)
    }
}
