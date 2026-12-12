use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
    D2D1_COLOR_SPACE_SRGB, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_EXTEND_MODE_CLAMP,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Glyphs, Palette, Rgba, kind_color};

use crate::brand::{BrandIcons, paint_kind_icon};
use crate::compact::{TextFormats, d2d_color};

pub const POPUP_CARD_W: f32 = 360.0;
pub const POPUP_CARD_H: f32 = 84.0;
pub const POPUP_PAD_X: f32 = 14.0;
pub const POPUP_PAD_Y: f32 = 26.0;
pub const POPUP_WIN_W: f32 = POPUP_CARD_W + POPUP_PAD_X * 2.0;
pub const POPUP_WIN_H: f32 = POPUP_CARD_H + POPUP_PAD_Y * 2.0;
pub const POPUP_EDGE: f32 = 16.0;
pub const POPUP_GAP: f32 = 8.0;
pub const MAX_POPUPS: usize = 5;
pub const POPUP_DURATION_S: f32 = 3.0;
pub const POPUP_FADE_OUT_S: f32 = 0.28;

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

    pub fn is_bottom(self) -> bool {
        matches!(self, Self::CenterBottom | Self::BottomLeft | Self::BottomRight)
    }
}

#[derive(Clone, Debug)]
pub struct PopupItem {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub age_s: f32,
    pub enter: f32,
    pub vanish: f32,
    pub hovered: bool,
    pub from_bottom: bool,
}

impl PopupItem {
    pub fn new(kind: String, title: String, body: String) -> Self {
        Self {
            kind,
            title,
            body,
            age_s: 0.0,
            enter: 0.0,
            vanish: 0.0,
            hovered: false,
            from_bottom: true,
        }
    }

    pub fn opacity(&self) -> f32 {
        if self.vanish > 0.0 {
            let v = self.vanish.clamp(0.0, 1.0);
            (1.0 - v * v).clamp(0.0, 1.0)
        } else {
            let t = (self.age_s / 0.16).clamp(0.0, 1.0);
            1.0 - (1.0 - t).powi(3)
        }
    }

    pub fn is_expired(&self) -> bool {
        self.vanish >= 1.0
    }
}

/// Computes the screen-logical window rectangle for popup slot `index` (0 = newest).
/// The returned rect includes transparent padding (`POPUP_PAD_X` / `POPUP_PAD_Y`) so the
/// card shadow, border, and spring entrance/exit motion never clip.
pub fn popup_slot_rect(work: RectF, pos: PopupPosition, scale: f32, index: usize) -> RectF {
    let s = scale.clamp(0.7, 1.6);
    let card_w = POPUP_CARD_W * s;
    let card_h = POPUP_CARD_H * s;
    let pad_x = POPUP_PAD_X * s;
    let pad_y = POPUP_PAD_Y * s;
    let step = (POPUP_CARD_H + POPUP_GAP) * s;
    let idx = index as f32;

    let card_x = match pos {
        PopupPosition::CenterBottom | PopupPosition::CenterTop => work.x + (work.w - card_w) * 0.5,
        PopupPosition::BottomLeft | PopupPosition::TopLeft => work.x + POPUP_EDGE,
        PopupPosition::BottomRight | PopupPosition::TopRight => {
            work.x + work.w - card_w - POPUP_EDGE
        }
    };
    let card_y = match pos {
        PopupPosition::CenterTop | PopupPosition::TopLeft | PopupPosition::TopRight => {
            work.y + POPUP_EDGE + idx * step
        }
        PopupPosition::CenterBottom | PopupPosition::BottomLeft | PopupPosition::BottomRight => {
            work.y + work.h - POPUP_EDGE - card_h - idx * step
        }
    };
    RectF {
        x: card_x - pad_x,
        y: card_y - pad_y,
        w: POPUP_WIN_W * s,
        h: POPUP_WIN_H * s,
    }
}

/// Paints a single desktop notification popup card onto a Direct2D context with
/// soft shadow, crisp high-contrast glass border, real app icon, and spring motion.
pub fn paint_popup_card(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    brands: &BrandIcons,
    rect: RectF,
    palette: &Palette,
    item: &PopupItem,
) {
    let alpha = item.opacity();
    if alpha <= 0.01 || rect.w <= 1.0 || rect.h <= 1.0 {
        return;
    }

    let sx = rect.w / POPUP_WIN_W;
    let sy = rect.h / POPUP_WIN_H;

    // Spring entrance (subtle elastic pop + slide) + cubic vanish exit.
    let enter = item.enter.clamp(0.0, 1.15);
    let v = item.vanish.clamp(0.0, 1.0);
    let ve = 1.0 - (1.0 - v).powi(3);
    let dir = if item.from_bottom { 1.0 } else { -1.0 };
    let slide_y = (1.0 - enter) * 20.0 * dir + ve * 16.0 * dir;
    let scale = ((0.88 + 0.12 * enter) * (1.0 - 0.12 * ve)).clamp(0.75, 1.04);

    let anchor_x = POPUP_WIN_W * 0.5;
    let anchor_y = if item.from_bottom {
        POPUP_PAD_Y + POPUP_CARD_H
    } else {
        POPUP_PAD_Y
    };

    // Compose: translate(rect.x, rect.y) * scale(sx, sy) * translate(anchor_x, anchor_y + slide_y) * scale(scale) * translate(-anchor_x, -anchor_y)
    let m11 = sx * scale;
    let m22 = sy * scale;
    let m31 = rect.x + sx * (anchor_x * (1.0 - scale));
    let m32 = rect.y + sy * (anchor_y * (1.0 - scale) + slide_y);
    let xform = Matrix3x2 {
        M11: m11,
        M12: 0.0,
        M21: 0.0,
        M22: m22,
        M31: m31,
        M32: m32,
    };

    let card = RectF {
        x: POPUP_PAD_X,
        y: POPUP_PAD_Y,
        w: POPUP_CARD_W,
        h: POPUP_CARD_H,
    };
    let card_d2d = D2D_RECT_F {
        left: card.x,
        top: card.y,
        right: card.x + card.w,
        bottom: card.y + card.h,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect: card_d2d,
        radiusX: 18.0,
        radiusY: 18.0,
    };

    unsafe {
        ctx.SetTransform(&xform);

        // 1. Multi-layer soft drop shadow for clean separation against any desktop background
        let shadows: [(f32, f32, f32); 3] = if palette.dark {
            [(12.0, 2.0, 0.16), (7.0, 1.5, 0.24), (3.0, 1.0, 0.34)]
        } else {
            [(12.0, 2.0, 0.10), (7.0, 1.5, 0.15), (3.0, 1.0, 0.20)]
        };
        for (spread, y_off, sa) in shadows {
            let sr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: card.x - spread * 0.5,
                    top: card.y - spread * 0.5 + y_off,
                    right: card.x + card.w + spread * 0.5,
                    bottom: card.y + card.h + spread * 0.5 + y_off,
                },
                radiusX: 18.0 + spread * 0.45,
                radiusY: 18.0 + spread * 0.45,
            };
            let sc = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: sa * alpha,
            };
            if let Ok(sb) = ctx.CreateSolidColorBrush(&sc, None) {
                ctx.FillRoundedRectangle(&sr, &sb);
            }
        }

        // 2. High-contrast frosted card background
        let bg_base = Rgba::new(palette.tint.r, palette.tint.g, palette.tint.b, 248);
        if let Some(t2) = palette.tint2 {
            let c2 = Rgba::new(t2.r, t2.g, t2.b, 248);
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: d2d_color(bg_base, alpha),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: d2d_color(c2, alpha),
                },
            ];
            if let Ok(coll) = ctx.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
            ) {
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: D2D_POINT_2F {
                        x: card.x,
                        y: card.y,
                    },
                    endPoint: D2D_POINT_2F {
                        x: card.x + card.w,
                        y: card.y + card.h,
                    },
                };
                if let Ok(gb) = ctx.CreateLinearGradientBrush(&props, None, &coll) {
                    ctx.FillRoundedRectangle(&rr, &gb);
                }
            }
        } else if let Ok(bg) = ctx.CreateSolidColorBrush(&d2d_color(bg_base, alpha), None) {
            ctx.FillRoundedRectangle(&rr, &bg);
        }

        // Inner card tint + subtle top specular sheen
        let inner_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: card.x + 1.0,
                top: card.y + 1.0,
                right: card.x + card.w - 1.0,
                bottom: card.y + card.h - 1.0,
            },
            radiusX: 17.0,
            radiusY: 17.0,
        };
        if let Ok(cb) = ctx.CreateSolidColorBrush(&d2d_color(palette.card, alpha), None) {
            ctx.FillRoundedRectangle(&inner_rr, &cb);
        }
        let sheen_top = if palette.dark { 0.07 } else { 0.30 };
        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: sheen_top * alpha,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.55,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.0,
                },
            },
        ];
        if let Ok(coll) = ctx.CreateGradientStopCollection(
            &sheen_stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: card.x,
                    y: card.y,
                },
                endPoint: D2D_POINT_2F {
                    x: card.x,
                    y: card.y + card.h,
                },
            };
            if let Ok(gb) = ctx.CreateLinearGradientBrush(&props, None, &coll) {
                ctx.FillRoundedRectangle(&inner_rr, &gb);
            }
        }

        // 3. Crisp dual border (high-contrast outer stroke + inner rim highlight)
        let outer_border = if palette.dark {
            Rgba::new(255, 255, 255, 64)
        } else {
            Rgba::new(20, 26, 38, 48)
        };
        if let Ok(ob) = ctx.CreateSolidColorBrush(&d2d_color(outer_border, alpha), None) {
            ctx.DrawRoundedRectangle(&rr, &ob, 1.25, None);
        }
        let rim_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: card.x + 1.5,
                top: card.y + 1.5,
                right: card.x + card.w - 1.5,
                bottom: card.y + card.h - 1.5,
            },
            radiusX: 16.5,
            radiusY: 16.5,
        };
        if let Ok(rb) = ctx.CreateSolidColorBrush(&d2d_color(palette.rim1, 0.90 * alpha), None) {
            ctx.DrawRoundedRectangle(&rim_rr, &rb, 1.0, None);
        }

        // 4. Left vertical brand accent bar
        let accent_rgba = if item.kind == "knowledge" {
            palette.on
        } else {
            kind_color(&item.kind)
        };
        let accent_bar = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: card.x + 4.0,
                top: card.y + 17.0,
                right: card.x + 7.2,
                bottom: card.y + card.h - 17.0,
            },
            radiusX: 1.6,
            radiusY: 1.6,
        };
        if let Ok(ab) = ctx.CreateSolidColorBrush(&d2d_color(accent_rgba, 0.95 * alpha), None) {
            ctx.FillRoundedRectangle(&accent_bar, &ab);
        }

        // 5. Real software brand icon chip (40x40), falling back to glyph chip for unknown kinds
        let icon_rect = RectF {
            x: card.x + 16.0,
            y: card.y + (card.h - 40.0) * 0.5,
            w: 40.0,
            h: 40.0,
        };
        if brands.get(&item.kind).is_some() {
            paint_kind_icon(ctx, brands, icon_rect, &item.kind, alpha);
        } else {
            let chip = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: icon_rect.x,
                    top: icon_rect.y,
                    right: icon_rect.x + icon_rect.w,
                    bottom: icon_rect.y + icon_rect.h,
                },
                radiusX: 11.0,
                radiusY: 11.0,
            };
            if let Ok(cb) = ctx.CreateSolidColorBrush(&d2d_color(accent_rgba, alpha), None) {
                ctx.FillRoundedRectangle(&chip, &cb);
            }
            let glyph = match item.kind.as_str() {
                "knowledge" => Glyphs::BOLT,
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
        }

        // 6. High-contrast title & body
        let tx = icon_rect.x + icon_rect.w + 13.0;
        let tr = card.x + card.w - 16.0;
        let title_w: Vec<u16> = item.title.encode_utf16().collect();
        let body_w: Vec<u16> = item.body.encode_utf16().collect();
        let _ = formats
            .title_sm
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = formats
            .body_sub
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        if let Ok(tb) = ctx.CreateSolidColorBrush(&d2d_color(palette.text, alpha), None) {
            ctx.DrawText(
                &title_w,
                &formats.title_sm,
                &D2D_RECT_F {
                    left: tx,
                    top: card.y + 15.0,
                    right: tr,
                    bottom: card.y + 39.0,
                },
                &tb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let body_alpha = if palette.dark { 0.84 } else { 0.78 } * alpha;
        if let Ok(sb) = ctx.CreateSolidColorBrush(&d2d_color(palette.text, body_alpha), None) {
            ctx.DrawText(
                &body_w,
                &formats.body_sub,
                &D2D_RECT_F {
                    left: tx,
                    top: card.y + 42.0,
                    right: tr,
                    bottom: card.y + card.h - 14.0,
                },
                &sb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // 7. Hover accent border indicating click-to-open
        if item.hovered {
            if let Ok(hb) = ctx.CreateSolidColorBrush(&d2d_color(accent_rgba, 0.95 * alpha), None) {
                ctx.DrawRoundedRectangle(&inner_rr, &hb, 2.0, None);
            }
        }

        ctx.SetTransform(&Matrix3x2::identity());
    }
}
