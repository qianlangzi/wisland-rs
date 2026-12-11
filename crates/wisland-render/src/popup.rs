use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Glyphs, Palette, kind_color};

use crate::compact::{TextFormats, d2d_color};

pub const POPUP_CARD_W: f32 = 360.0;
pub const POPUP_CARD_H: f32 = 84.0;
pub const POPUP_EDGE: f32 = 16.0;
pub const POPUP_GAP: f32 = 6.0;
pub const MAX_POPUPS: usize = 5;
pub const POPUP_DURATION_S: f32 = 3.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PopupPosition {
    CenterBottom,
    CenterTop,
    BottomLeft,
    #[default]
    BottomRight,
    TopLeft,
    TopRight,
}

impl PopupPosition {
    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "center_bottom" => Self::CenterBottom,
            "center_top" => Self::CenterTop,
            "bottom_left" => Self::BottomLeft,
            "top_left" => Self::TopLeft,
            "top_right" => Self::TopRight,
            _ => Self::BottomRight,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PopupItem {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub age_s: f32,
}

impl PopupItem {
    pub fn opacity(&self) -> f32 {
        if self.age_s < 0.18 {
            (self.age_s / 0.18).clamp(0.0, 1.0)
        } else if self.age_s > POPUP_DURATION_S {
            (1.0 - (self.age_s - POPUP_DURATION_S) / 0.26).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    pub fn is_expired(&self) -> bool {
        self.age_s >= POPUP_DURATION_S + 0.26
    }
}

/// Computes the screen-logical card rectangle for popup slot `index` (0 = newest).
pub fn popup_slot_rect(work: RectF, pos: PopupPosition, scale: f32, index: usize) -> RectF {
    let s = scale.clamp(0.7, 1.6);
    let w = POPUP_CARD_W * s;
    let h = POPUP_CARD_H * s;
    let step = (POPUP_CARD_H + POPUP_GAP) * s;
    let idx = index as f32;

    let x = match pos {
        PopupPosition::CenterBottom | PopupPosition::CenterTop => work.x + (work.w - w) * 0.5,
        PopupPosition::BottomLeft | PopupPosition::TopLeft => work.x + POPUP_EDGE,
        PopupPosition::BottomRight | PopupPosition::TopRight => work.x + work.w - w - POPUP_EDGE,
    };
    let y = match pos {
        PopupPosition::CenterTop | PopupPosition::TopLeft | PopupPosition::TopRight => {
            work.y + POPUP_EDGE + idx * step
        }
        PopupPosition::CenterBottom | PopupPosition::BottomLeft | PopupPosition::BottomRight => {
            work.y + work.h - POPUP_EDGE - h - idx * step
        }
    };
    RectF { x, y, w, h }
}

/// Paints a single desktop notification popup card onto a Direct2D context.
pub fn paint_popup_card(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    rect: RectF,
    palette: &Palette,
    item: &PopupItem,
) {
    let alpha = item.opacity();
    if alpha <= 0.01 {
        return;
    }
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect.x,
            top: rect.y,
            right: rect.x + rect.w,
            bottom: rect.y + rect.h,
        },
        radiusX: 16.0,
        radiusY: 16.0,
    };

    unsafe {
        if let Ok(bg) = ctx.CreateSolidColorBrush(&d2d_color(palette.tint, 0.92 * alpha), None) {
            ctx.FillRoundedRectangle(&rr, &bg);
        }
        if let Ok(border) = ctx.CreateSolidColorBrush(&d2d_color(palette.rim1, 0.85 * alpha), None)
        {
            ctx.DrawRoundedRectangle(&rr, &border, 1.0, None);
        }

        // Brand accent chip
        let chip = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect.x + 14.0,
                top: rect.y + (rect.h - 38.0) * 0.5,
                right: rect.x + 52.0,
                bottom: rect.y + (rect.h + 38.0) * 0.5,
            },
            radiusX: 10.0,
            radiusY: 10.0,
        };
        let accent = d2d_color(kind_color(&item.kind), alpha);
        if let Ok(cb) = ctx.CreateSolidColorBrush(&accent, None) {
            ctx.FillRoundedRectangle(&chip, &cb);
        }
        let glyph = match item.kind.as_str() {
            "mail" => Glyphs::MAIL,
            _ => Glyphs::MESSAGE,
        };
        let g_w: Vec<u16> = glyph.to_string().encode_utf16().collect();
        let _ = formats.icon_md.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        if let Ok(fg) = ctx.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: alpha,
            },
            None,
        ) {
            ctx.DrawText(
                &g_w,
                &formats.icon_md,
                &chip.rect,
                &fg,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // Title & body
        let title_w: Vec<u16> = item.title.encode_utf16().collect();
        let body_w: Vec<u16> = item.body.encode_utf16().collect();
        let _ = formats
            .time_bold
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = formats
            .body_sub
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        if let Ok(tb) = ctx.CreateSolidColorBrush(&d2d_color(palette.text, alpha), None) {
            ctx.DrawText(
                &title_w,
                &formats.time_bold,
                &D2D_RECT_F {
                    left: rect.x + 64.0,
                    top: rect.y + 14.0,
                    right: rect.x + rect.w - 14.0,
                    bottom: rect.y + 38.0,
                },
                &tb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        if let Ok(sb) = ctx.CreateSolidColorBrush(&d2d_color(palette.text, palette.t2 * alpha), None)
        {
            ctx.DrawText(
                &body_w,
                &formats.body_sub,
                &D2D_RECT_F {
                    left: rect.x + 64.0,
                    top: rect.y + 40.0,
                    right: rect.x + rect.w - 14.0,
                    bottom: rect.y + rect.h - 12.0,
                },
                &sb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}
