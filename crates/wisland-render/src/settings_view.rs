use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use wisland_core::shape::{PointF, RectF};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};

pub const SETTINGS_CATEGORIES: &[(&str, &str, char, u32)] = &[
    ("look", "外观与交互", Glyphs::EYE, 0x3B82F6),
    ("hotkeys", "全局热键", Glyphs::BOLT, 0xF59E0B),
    ("media", "媒体与歌词", Glyphs::MUSIC, 0xEC4899),
    ("notify", "消息与邮件", Glyphs::MESSAGE, 0x10B981),
    ("stocks", "股票", Glyphs::STOCK, 0xEF4444),
    ("weather", "天气", Glyphs::CLOUD, 0x0EA5E9),
    ("translate", "翻译", Glyphs::TRANSLATE, 0x8B5CF6),
    ("launcher", "剪贴板与启动器", Glyphs::CLIP, 0xF97316),
    ("knowledge", "知识收集", Glyphs::BOLT, 0x6366F1),
    ("system", "系统与控制", Glyphs::SLIDERS, 0x475569),
    ("about", "关于", Glyphs::INFO, 0x7C3AED),
];

#[derive(Clone, Debug)]
pub struct SettingRowView {
    pub key: String,
    pub label: String,
    pub value: String,
    pub toggleable: bool,
}

#[derive(Clone, Debug)]
pub struct SettingsViewState {
    pub open: bool,
    pub category_idx: usize,
    pub rows: Vec<SettingRowView>,
    pub version_label: String,
    pub gpu_label: String,
    pub custom_build: bool,
}

impl Default for SettingsViewState {
    fn default() -> Self {
        Self {
            open: false,
            category_idx: 0,
            rows: Vec::new(),
            version_label: "Wisland Rust 0.1.0".into(),
            gpu_label: "Intel(R) Arc(TM) Graphics (LowPower)".into(),
            custom_build: true,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SettingsHitZones {
    pub close_btn: Option<RectF>,
    pub categories: Vec<(usize, RectF)>,
    pub row_actions: Vec<(String, RectF)>,
}

impl SettingsHitZones {
    pub fn hit_close(&self, pt: PointF) -> bool {
        self.close_btn.is_some_and(|r| contains(r, pt))
    }

    pub fn hit_category(&self, pt: PointF) -> Option<usize> {
        self.categories
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(i, _)| *i)
    }

    pub fn hit_row_action(&self, pt: PointF) -> Option<&str> {
        self.row_actions
            .iter()
            .find(|(_, r)| contains(*r, pt))
            .map(|(k, _)| k.as_str())
    }
}

fn contains(r: RectF, pt: PointF) -> bool {
    pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h
}

pub fn layout_settings_hit_zones(content: RectF, state: &SettingsViewState) -> SettingsHitZones {
    let mut zones = SettingsHitZones::default();
    let nav_w = 148.0;
    let right_x = content.x + nav_w + 10.0;
    let right_w = (content.w - nav_w - 10.0).max(120.0);

    zones.close_btn = Some(RectF {
        x: right_x + right_w - 64.0,
        y: content.y,
        w: 64.0,
        h: 26.0,
    });

    for (i, _) in SETTINGS_CATEGORIES.iter().take(10).enumerate() {
        zones.categories.push((
            i,
            RectF {
                x: content.x,
                y: content.y + i as f32 * 30.0,
                w: nav_w,
                h: 26.0,
            },
        ));
    }

    for (i, row) in state.rows.iter().take(6).enumerate() {
        if row.toggleable {
            zones.row_actions.push((
                row.key.clone(),
                RectF {
                    x: right_x + right_w - 118.0,
                    y: content.y + 38.0 + i as f32 * 44.0 + 6.0,
                    w: 106.0,
                    h: 26.0,
                },
            ));
        }
    }
    zones
}

pub fn paint_settings_view(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &SettingsViewState,
    alpha: f32,
) {
    let zones = layout_settings_hit_zones(content, state);
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    // Left category rail
    for &(idx, r) in &zones.categories {
        let (_, label, glyph, hex) = SETTINGS_CATEGORIES[idx];
        let active = idx == state.category_idx;
        if active {
            fill_rr(ctx, r, 10.0, d2d_color(palette.pill, alpha));
        }
        let badge_r = RectF {
            x: r.x + 6.0,
            y: r.y + 4.0,
            w: 18.0,
            h: 18.0,
        };
        fill_rr(ctx, badge_r, 6.0, d2d_color(Rgba::rgb(hex), alpha));
        draw_txt(
            ctx,
            &formats.icon_sm,
            &glyph.to_string(),
            badge_r,
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: alpha,
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        let fg = if active {
            d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha)
        } else {
            text2
        };
        draw_txt(
            ctx,
            &formats.body_sub,
            label,
            RectF {
                x: r.x + 30.0,
                y: r.y,
                w: r.w - 34.0,
                h: r.h,
            },
            fg,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }

    // Right settings panel
    let nav_w = 148.0;
    let right_x = content.x + nav_w + 10.0;
    let right_w = (content.w - nav_w - 10.0).max(120.0);
    let (_, cat_title, _, _) = SETTINGS_CATEGORIES
        .get(state.category_idx)
        .copied()
        .unwrap_or(SETTINGS_CATEGORIES[0]);

    draw_txt(
        ctx,
        &formats.time_bold,
        cat_title,
        RectF {
            x: right_x + 4.0,
            y: content.y,
            w: right_w - 76.0,
            h: 26.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    if let Some(cb) = zones.close_btn {
        fill_rr(ctx, cb, 12.0, d2d_color(palette.card, alpha));
        draw_txt(
            ctx,
            &formats.body_sub,
            "返回",
            cb,
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    for (i, row) in state.rows.iter().take(6).enumerate() {
        let rr = RectF {
            x: right_x,
            y: content.y + 38.0 + i as f32 * 44.0,
            w: right_w,
            h: 38.0,
        };
        fill_rr(ctx, rr, 10.0, d2d_color(palette.card, alpha));
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.label,
            RectF {
                x: rr.x + 12.0,
                y: rr.y,
                w: rr.w - 134.0,
                h: rr.h,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let val_r = RectF {
            x: rr.x + rr.w - 118.0,
            y: rr.y + 6.0,
            w: 106.0,
            h: 26.0,
        };
        if row.toggleable {
            fill_rr(ctx, val_r, 8.0, d2d_color(palette.on, 0.22 * alpha));
            draw_txt(
                ctx,
                &formats.body_sub,
                &row.value,
                val_r,
                d2d_color(palette.on, alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        } else {
            draw_txt(
                ctx,
                &formats.body_sub,
                &row.value,
                val_r,
                text3,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        }
    }
}

fn fill_rr(ctx: &ID2D1DeviceContext, r: RectF, radius: f32, color: D2D1_COLOR_F) {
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
        if let Ok(b) = ctx.CreateSolidColorBrush(&color, None) {
            ctx.FillRoundedRectangle(&rr, &b);
        }
    }
}

fn draw_txt(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: RectF,
    color: D2D1_COLOR_F,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) {
    if text.is_empty() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let d2d_r = D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    };
    unsafe {
        let _ = fmt.SetTextAlignment(align);
        if let Ok(b) = ctx.CreateSolidColorBrush(&color, None) {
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
