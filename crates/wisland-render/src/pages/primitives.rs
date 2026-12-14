use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, IDWriteTextFormat,
};
use wisland_core::shape::RectF;

use crate::compact::TextFormats;
use crate::expanded::ExpandedRenderState;

pub(crate) fn fill_rr(ctx: &ID2D1DeviceContext, r: RectF, radius: f32, color: D2D1_COLOR_F) {
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.x,
            top: r.y,
            right: r.x + r.w,
            bottom: r.y + r.h,
        },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Some(b) = crate::d2d::solid_brush(ctx, &color) {
            ctx.FillRoundedRectangle(&rr, &b);
        }
    }
}

pub(crate) fn stroke_rr(
    ctx: &ID2D1DeviceContext,
    r: RectF,
    radius: f32,
    color: D2D1_COLOR_F,
    width: f32,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.x,
            top: r.y,
            right: r.x + r.w,
            bottom: r.y + r.h,
        },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Some(b) = crate::d2d::solid_brush(ctx, &color) {
            ctx.DrawRoundedRectangle(&rr, &b, width, None);
        }
    }
}

pub(crate) fn fill_circle(
    ctx: &ID2D1DeviceContext,
    cx: f32,
    cy: f32,
    radius: f32,
    color: D2D1_COLOR_F,
) {
    let el = D2D1_ELLIPSE {
        point: D2D_POINT_2F { x: cx, y: cy },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Some(b) = crate::d2d::solid_brush(ctx, &color) {
            ctx.FillEllipse(&el, &b);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_rr_linear_grad(
    formats: &TextFormats,
    ctx: &ID2D1DeviceContext,
    r: RectF,
    radius: f32,
    x0: f32,
    x1: f32,
    c0: D2D1_COLOR_F,
    c1: D2D1_COLOR_F,
) {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: c0,
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: c1,
        },
    ];
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.x,
            top: r.y,
            right: r.x + r.w,
            bottom: r.y + r.h,
        },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Some((sc, opacity)) = crate::d2d::gradient_stops(formats, ctx, &stops) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: x0, y: r.y },
                endPoint: D2D_POINT_2F { x: x1, y: r.y },
            };
            if let Ok(gb) = ctx.CreateLinearGradientBrush(&props, None, &sc) {
                gb.SetOpacity(opacity);
                ctx.FillRoundedRectangle(&rr, &gb);
            }
        }
    }
}

pub(crate) fn draw_txt(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    r: RectF,
    color: D2D1_COLOR_F,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) {
    if text.is_empty() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let d2d_r = D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    };
    unsafe {
        let _ = fmt.SetTextAlignment(align);
        if let Some(b) = crate::d2d::solid_brush(ctx, &color) {
            ctx.DrawText(
                &wide,
                fmt,
                &d2d_r,
                &b,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

pub(crate) fn is_hovered(state: &ExpandedRenderState, r: RectF) -> bool {
    state.hover_pos.is_some_and(|pt| {
        pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h
    })
}

pub(crate) fn sliding_rect(rects: &[RectF], anim: f32) -> RectF {
    let max_idx = rects.len().saturating_sub(1);
    if max_idx == 0 {
        return rects[0];
    }
    let clamped = anim.clamp(0.0, max_idx as f32);
    let i0 = (clamped.floor() as usize).min(max_idx);
    let i1 = (i0 + 1).min(max_idx);
    let frac = clamped - i0 as f32;
    let a = rects[i0];
    let b = rects[i1];
    let overshoot = anim - clamped;
    let step_x = if max_idx > 0 {
        (rects[max_idx].x - rects[0].x) / max_idx as f32
    } else {
        0.0
    };
    RectF {
        x: a.x + (b.x - a.x) * frac + overshoot * step_x * 0.45,
        y: a.y + (b.y - a.y) * frac,
        w: a.w + (b.w - a.w) * frac,
        h: a.h + (b.h - a.h) * frac,
    }
}
