use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Glyphs, Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};
use crate::expanded::ExpandedRenderState;

use super::M4PagesData;
use super::primitives::{draw_txt, fill_circle, fill_rr, is_hovered, sliding_rect, stroke_rr};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ControlAction {
    VolumeMute,
    Volume(f32),
    Brightness(f32),
    ClashOpen,
    ClashMode(&'static str),
    ClashNodeMenu,
    ToggleWifi,
    ToggleBluetooth,
    ToggleSysProxy,
    ToggleTun,
    OpenDownloads,
    OpenTaskManager,
    OpenWindowsSettings,
}

#[derive(Clone, Copy, Debug)]
pub struct ControlsLayout {
    pub metric_cards: [RectF; 3],
    pub download_card: RectF,
    pub vol_slider: RectF,
    pub vol_icon: RectF,
    pub bri_slider: RectF,
    pub clash_card: RectF,
    pub clash_open: RectF,
    pub clash_modes: [(&'static str, RectF); 3],
    pub clash_node: RectF,
    pub sub_area: RectF,
    pub tiles: [RectF; 4],
}

impl ControlsLayout {
    pub fn new(content: RectF) -> Self {
        let right_w = 270.0;
        let left_w = (content.w - right_w - 10.0).max(200.0);
        let vol_slider = RectF {
            x: content.x,
            y: content.y,
            w: left_w,
            h: 36.0,
        };
        let vol_icon = RectF {
            x: vol_slider.x,
            y: vol_slider.y,
            w: 36.0,
            h: 36.0,
        };
        let bri_slider = RectF {
            x: content.x,
            y: content.y + 42.0,
            w: left_w,
            h: 36.0,
        };
        let clash_card = RectF {
            x: content.x,
            y: content.y + 84.0,
            w: left_w,
            h: 82.0,
        };
        let clash_open = RectF {
            x: clash_card.x + clash_card.w - 34.0,
            y: clash_card.y + 8.0,
            w: 26.0,
            h: 26.0,
        };
        let seg_x = clash_card.x + 12.0;
        let seg_y = clash_card.y + 44.0;
        let seg_w = 54.0;
        let clash_modes = [
            (
                "rule",
                RectF {
                    x: seg_x,
                    y: seg_y,
                    w: seg_w,
                    h: 28.0,
                },
            ),
            (
                "global",
                RectF {
                    x: seg_x + seg_w,
                    y: seg_y,
                    w: seg_w,
                    h: 28.0,
                },
            ),
            (
                "direct",
                RectF {
                    x: seg_x + seg_w * 2.0,
                    y: seg_y,
                    w: seg_w,
                    h: 28.0,
                },
            ),
        ];
        let node_w = (clash_card.w - 12.0 - seg_w * 3.0 - 18.0).clamp(76.0, 146.0);
        let clash_node = RectF {
            x: clash_card.x + clash_card.w - node_w - 10.0,
            y: seg_y,
            w: node_w,
            h: 28.0,
        };
        let sub_area = RectF {
            x: content.x + 12.0,
            y: clash_card.y + clash_card.h + 6.0,
            w: (left_w - 22.0).max(80.0),
            h: 24.0,
        };
        let gx = content.x + content.w - right_w;
        let metric_h = 48.0;
        let metric_gap = 8.0;
        let metric_w = (right_w - metric_gap * 2.0) / 3.0;
        let metric_cards = std::array::from_fn(|i| RectF {
            x: gx + i as f32 * (metric_w + metric_gap),
            y: content.y,
            w: metric_w,
            h: metric_h,
        });
        let download_card = RectF {
            x: gx,
            y: content.y,
            w: right_w,
            h: metric_h,
        };
        let tw = 131.0;
        let th = 66.0;
        let gy = content.y + metric_h + 8.0;
        let tiles = std::array::from_fn(|i| RectF {
            x: gx + (i % 2) as f32 * (tw + 8.0),
            y: gy + (i / 2) as f32 * (th + 8.0),
            w: tw,
            h: th,
        });
        Self {
            metric_cards,
            download_card,
            vol_slider,
            vol_icon,
            bri_slider,
            clash_card,
            clash_open,
            clash_modes,
            clash_node,
            sub_area,
            tiles,
        }
    }

    pub fn quick_tool_buttons(&self) -> [RectF; 3] {
        let gap = 8.0;
        let inner_w = (self.clash_card.w - 24.0 - gap * 2.0).max(90.0);
        let bw = inner_w / 3.0;
        let y = self.clash_card.y + 42.0;
        std::array::from_fn(|i| RectF {
            x: self.clash_card.x + 12.0 + i as f32 * (bw + gap),
            y,
            w: bw,
            h: 28.0,
        })
    }

    pub fn slider_ratio(track: RectF, x: f32) -> f32 {
        let usable = (track.w - track.h).max(1.0);
        let start = track.x + track.h * 0.5;
        ((x - start) / usable).clamp(0.0, 1.0)
    }

    pub fn hit(&self, pt: wisland_core::shape::PointF, d: &M4PagesData) -> Option<ControlAction> {
        let hit = |r: RectF| pt.x >= r.x && pt.x < r.x + r.w && pt.y >= r.y && pt.y < r.y + r.h;
        if !d.download_name.is_empty() && hit(self.download_card) {
            return Some(ControlAction::OpenDownloads);
        }
        if hit(self.vol_icon) {
            return Some(ControlAction::VolumeMute);
        }
        if hit(self.vol_slider) && self.vol_slider.w > 1.0 {
            return Some(ControlAction::Volume(Self::slider_ratio(
                self.vol_slider,
                pt.x,
            )));
        }
        if hit(self.bri_slider) && self.bri_slider.w > 1.0 && d.brightness_pct.is_some() {
            return Some(ControlAction::Brightness(Self::slider_ratio(
                self.bri_slider,
                pt.x,
            )));
        }
        if d.clash_ok {
            if hit(self.clash_open) {
                return Some(ControlAction::ClashOpen);
            }
            for (mode, r) in self.clash_modes {
                if hit(r) {
                    return Some(ControlAction::ClashMode(mode));
                }
            }
            if hit(self.clash_node) {
                return Some(ControlAction::ClashNodeMenu);
            }
        } else {
            let [b0, b1, b2] = self.quick_tool_buttons();
            if hit(b0) {
                return Some(ControlAction::OpenTaskManager);
            }
            if hit(b1) {
                return Some(ControlAction::OpenDownloads);
            }
            if hit(b2) {
                return Some(ControlAction::OpenWindowsSettings);
            }
        }
        if hit(self.tiles[0]) {
            return Some(ControlAction::ToggleWifi);
        }
        if hit(self.tiles[1]) {
            return Some(ControlAction::ToggleBluetooth);
        }
        if hit(self.tiles[2]) {
            return Some(ControlAction::ToggleSysProxy);
        }
        if hit(self.tiles[3]) && d.clash_ok {
            return Some(ControlAction::ToggleTun);
        }
        None
    }
}

/// ControlsPage matching `wisland/ui/pages/system.py::ControlsPage`:
/// Left column (thick pill Volume slider + Brightness slider + Clash Verge card w/ Segmented)
/// + Right column (270px 2x2 Tile grid: WLAN / 蓝牙 / 系统代理 / TUN 模式).
pub fn paint_controls_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let pill_fg = d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha);
    let d = &state.m4;
    let layout = ControlsLayout::new(content);

    // 0. Top System Monitor / Active Download status bar (h=34, r=14)
    paint_status_bar(ctx, formats, &layout, d, state, palette, alpha);

    // 1. Thick pill Volume slider (h=36, r=18)
    let vol_glyph = if d.volume_muted || state.volume_pct == 0 {
        Glyphs::MUTE
    } else if state.volume_pct < 34 {
        Glyphs::VOLUME_LOW
    } else {
        Glyphs::VOLUME
    };
    let vol_label = if d.volume_muted {
        "静音".to_owned()
    } else {
        state.volume_pct.to_string()
    };
    paint_thick_slider(
        ctx,
        formats,
        layout.vol_slider,
        vol_glyph,
        if d.volume_muted {
            0.0
        } else {
            state.volume_pct as f32 / 100.0
        },
        &vol_label,
        palette,
        alpha,
    );

    // 2. Thick pill Brightness slider (h=36, r=18)
    let (bri_ratio, bri_label) = match d.brightness_pct {
        Some(v) => (v as f32 / 100.0, v.to_string()),
        None => (0.0, "不支持".to_owned()),
    };
    paint_thick_slider(
        ctx,
        formats,
        layout.bri_slider,
        Glyphs::SUN,
        bri_ratio,
        &bri_label,
        palette,
        alpha,
    );

    // 3. Clash Verge Card (h=82, r=18)
    let clash_r = layout.clash_card;
    fill_rr(ctx, clash_r, 18.0, d2d_color(palette.card, alpha));
    if !d.clash_ok {
        draw_txt(
            ctx,
            &formats.nav_bold,
            "系统快捷工具",
            RectF {
                x: clash_r.x + 14.0,
                y: clash_r.y + 8.0,
                w: clash_r.w - 28.0,
                h: 26.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        for (btn_r, label) in
            layout
                .quick_tool_buttons()
                .into_iter()
                .zip(["任务管理器", "下载目录", "系统设置"])
        {
            let hov = is_hovered(state, btn_r);
            fill_rr(
                ctx,
                btn_r,
                14.0,
                d2d_color(if hov { palette.hover } else { palette.track }, alpha),
            );
            stroke_rr(
                ctx,
                btn_r,
                14.0,
                d2d_color(palette.text, (if hov { 0.24 } else { 0.12 }) * alpha),
                1.0,
            );
            draw_txt(
                ctx,
                &formats.body_sub,
                label,
                btn_r,
                if hov { text1 } else { text2 },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    } else {
        draw_txt(
            ctx,
            &formats.nav_bold,
            "Clash Verge",
            RectF {
                x: clash_r.x + 14.0,
                y: clash_r.y + 8.0,
                w: 112.0,
                h: 26.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        if !d.clash_speed.is_empty() {
            draw_txt(
                ctx,
                &formats.label_sm,
                &d.clash_speed,
                RectF {
                    x: clash_r.x + 116.0,
                    y: clash_r.y + 8.0,
                    w: (clash_r.w - 156.0).max(40.0),
                    h: 26.0,
                },
                text2,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        }
        draw_txt(
            ctx,
            &formats.icon_sm,
            &Glyphs::OPEN.to_string(),
            layout.clash_open,
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );

        // Segmented mode selector with smooth spring-sliding active pill
        let mode_rects = [
            layout.clash_modes[0].1,
            layout.clash_modes[1].1,
            layout.clash_modes[2].1,
        ];
        let mp = sliding_rect(&mode_rects, d.clash_mode_anim);
        fill_rr(ctx, mp, 14.0, d2d_color(palette.pill, alpha));
        stroke_rr(ctx, mp, 14.0, d2d_color(palette.rim1, 0.35 * alpha), 1.0);
        for ((key, item_r), label) in layout.clash_modes.into_iter().zip(["规则", "全局", "直连"])
        {
            let active = d.clash_mode.eq_ignore_ascii_case(key);
            let hov = !active && is_hovered(state, item_r);
            if hov {
                fill_rr(ctx, item_r, 14.0, d2d_color(palette.hover, 0.7 * alpha));
            }
            draw_txt(
                ctx,
                if active {
                    &formats.nav_bold
                } else {
                    &formats.body_sub
                },
                label,
                item_r,
                if active {
                    pill_fg
                } else if hov {
                    text1
                } else {
                    text2
                },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }

        // Current node pill button on the right of the Clash card
        let node_r = layout.clash_node;
        let node_hov = is_hovered(state, node_r);
        fill_rr(
            ctx,
            node_r,
            14.0,
            d2d_color(palette.hover, if node_hov { 1.0 } else { 0.82 } * alpha),
        );
        if node_hov {
            stroke_rr(
                ctx,
                node_r,
                14.0,
                d2d_color(palette.rim1, 0.45 * alpha),
                1.0,
            );
        }
        draw_txt(
            ctx,
            &formats.icon_sm,
            &Glyphs::GLOBE.to_string(),
            RectF {
                x: node_r.x + 8.0,
                y: node_r.y,
                w: 18.0,
                h: node_r.h,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        let node_label = if !d.clash_node.is_empty() {
            d.clash_node.as_str()
        } else {
            "—"
        };
        draw_txt(
            ctx,
            &formats.body_sub,
            node_label,
            RectF {
                x: node_r.x + 28.0,
                y: node_r.y,
                w: (node_r.w - 36.0).max(20.0),
                h: node_r.h,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }

    // 3b. Subscription usage bar below Clash card (when quota is available)
    if d.clash_ok && d.clash_sub_total > 0 {
        let sa = layout.sub_area;
        let used_text = format!(
            "已用 {} / {}",
            fmt_bytes_short(d.clash_sub_used),
            fmt_bytes_short(d.clash_sub_total)
        );
        let ratio = (d.clash_sub_used as f64 / d.clash_sub_total as f64).clamp(0.0, 1.0) as f32;
        let pct_text = format!("{}%", (ratio * 100.0).round() as u32);
        draw_txt(
            ctx,
            &formats.label_sm,
            &used_text,
            RectF {
                x: sa.x,
                y: sa.y,
                w: sa.w - 48.0,
                h: 15.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            &pct_text,
            RectF {
                x: sa.x + sa.w - 48.0,
                y: sa.y,
                w: 48.0,
                h: 15.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        let bar_r = RectF {
            x: sa.x,
            y: sa.y + 18.0,
            w: sa.w,
            h: 4.0,
        };
        fill_rr(ctx, bar_r, 2.0, d2d_color(palette.track, alpha));
        let fill_w = (bar_r.w * ratio).max(4.0).min(bar_r.w);
        fill_rr(
            ctx,
            RectF { w: fill_w, ..bar_r },
            2.0,
            d2d_color(palette.on, alpha),
        );
    }

    // 4. Right Column: 2x2 Tile Grid (w=270, each tile 131x68, r=18)
    let tiles = [
        (
            Glyphs::WIFI,
            "WLAN",
            if d.wifi_on {
                "已开启"
            } else if d.wifi_available {
                "已关闭"
            } else {
                "点击打开设置"
            },
            d.wifi_on,
        ),
        (
            Glyphs::BT,
            "蓝牙",
            if d.bt_on {
                "已开启"
            } else if d.bt_available {
                "已关闭"
            } else {
                "点击打开设置"
            },
            d.bt_on,
        ),
        (
            Glyphs::GLOBE,
            "系统代理",
            if d.clash_sysproxy {
                "127.0.0.1"
            } else {
                "已关闭"
            },
            d.clash_sysproxy,
        ),
        (
            Glyphs::BOLT,
            "TUN 模式",
            if d.clash_tun {
                "已开启"
            } else {
                "已关闭"
            },
            d.clash_tun,
        ),
    ];
    for ((glyph, title, sub, on), r) in tiles.into_iter().zip(layout.tiles) {
        let hov = is_hovered(state, r);
        fill_rr(ctx, r, 18.0, d2d_color(palette.card, alpha));
        if hov {
            fill_rr(
                ctx,
                r,
                18.0,
                d2d_color(
                    palette.hover,
                    if state.pointer_down { 1.0 } else { 0.8 } * alpha,
                ),
            );
            stroke_rr(ctx, r, 18.0, d2d_color(palette.rim1, 0.45 * alpha), 1.0);
        }
        let cx = r.x + 26.0;
        let cy = r.y + r.h * 0.5;
        let circle_bg = if on {
            d2d_color(palette.on, alpha)
        } else {
            d2d_color(palette.hover, alpha)
        };
        let glyph_fg = if on {
            d2d_color(palette.on_fg, alpha)
        } else {
            text1
        };
        fill_circle(ctx, cx, cy, 16.0, circle_bg);
        draw_txt(
            ctx,
            &formats.icon_sm,
            &glyph.to_string(),
            RectF {
                x: cx - 16.0,
                y: cy - 16.0,
                w: 32.0,
                h: 32.0,
            },
            glyph_fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.nav_bold,
            title,
            RectF {
                x: r.x + 50.0,
                y: r.y + 14.0,
                w: r.w - 56.0,
                h: 20.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            sub,
            RectF {
                x: r.x + 50.0,
                y: r.y + 36.0,
                w: r.w - 56.0,
                h: 18.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }
}

fn fmt_bytes_short(bytes: u64) -> String {
    let mut v = bytes as f64;
    for unit in ["B", "K", "M", "G", "T"] {
        if v < 1024.0 || unit == "T" {
            return if v >= 100.0 || unit == "B" {
                format!("{}{unit}", v.round() as u64)
            } else {
                format!("{v:.1}{unit}")
            };
        }
        v /= 1024.0;
    }
    format!("{bytes}B")
}

#[allow(clippy::too_many_arguments)]
fn paint_thick_slider(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    r: RectF,
    glyph: char,
    ratio: f32,
    label: &str,
    palette: &Palette,
    alpha: f32,
) {
    let rad = r.h * 0.5;
    fill_rr(ctx, r, rad, d2d_color(palette.track, alpha));
    let ratio = ratio.clamp(0.0, 1.0);
    let fill_w = r.h + (r.w - r.h).max(0.0) * ratio;
    if ratio > 0.005 {
        fill_rr(
            ctx,
            RectF {
                w: fill_w.min(r.w),
                ..r
            },
            rad,
            d2d_color(palette.fill, alpha),
        );
    }
    // Icon on left (dark ink when resting on bright white fill)
    let icon_fg = if ratio > 0.08 {
        d2d_color(Rgba::new(20, 20, 24, 230), alpha)
    } else {
        d2d_color(palette.text, alpha)
    };
    draw_txt(
        ctx,
        &formats.icon_sm,
        &glyph.to_string(),
        RectF {
            x: r.x + 8.0,
            y: r.y,
            w: 24.0,
            h: r.h,
        },
        icon_fg,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    let val_fg = if ratio > 0.84 {
        d2d_color(Rgba::new(20, 20, 24, 220), alpha)
    } else {
        d2d_color(palette.text, palette.t2 * alpha)
    };
    draw_txt(
        ctx,
        &formats.body_sub,
        label,
        RectF {
            x: r.x + r.w - 48.0,
            y: r.y,
            w: 36.0,
            h: r.h,
        },
        val_fg,
        DWRITE_TEXT_ALIGNMENT_TRAILING,
    );
}

fn paint_status_bar(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    layout: &ControlsLayout,
    d: &M4PagesData,
    state: &ExpandedRenderState,
    palette: &Palette,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let green = d2d_color(Rgba::rgb(0x30D158), alpha);
    let cyan = d2d_color(Rgba::rgb(0x64D2FF), alpha);
    let warn = d2d_color(Rgba::rgb(0xFF9F0A), alpha);

    if !d.download_name.is_empty() {
        let dl_r = layout.download_card;
        let hov = is_hovered(state, dl_r);
        fill_rr(ctx, dl_r, 15.0, d2d_color(palette.card, alpha));
        if hov {
            fill_rr(ctx, dl_r, 15.0, d2d_color(palette.hover, 0.85 * alpha));
            stroke_rr(ctx, dl_r, 15.0, d2d_color(palette.rim1, 0.45 * alpha), 1.0);
        }
        draw_txt(
            ctx,
            &formats.nav_bold,
            &format!("↓ {}", d.download_name),
            RectF {
                x: dl_r.x + 12.0,
                y: dl_r.y + 6.0,
                w: dl_r.w - 24.0,
                h: 18.0,
            },
            green,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            &d.download_meta,
            RectF {
                x: dl_r.x + 12.0,
                y: dl_r.y + 25.0,
                w: dl_r.w - 86.0,
                h: 16.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            "打开目录",
            RectF {
                x: dl_r.x + dl_r.w - 72.0,
                y: dl_r.y + 25.0,
                w: 60.0,
                h: 16.0,
            },
            if hov { text1 } else { text2 },
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        return;
    }

    // Card 0: CPU % with sleek mini bar
    let cpu_r = layout.metric_cards[0];
    fill_rr(ctx, cpu_r, 15.0, d2d_color(palette.card, alpha));
    let cpu_high = d.sys_cpu_pct >= 80;
    draw_txt(
        ctx,
        &formats.label_sm,
        "CPU",
        RectF {
            x: cpu_r.x + 10.0,
            y: cpu_r.y + 8.0,
            w: 32.0,
            h: 16.0,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_txt(
        ctx,
        &formats.nav_bold,
        &format!("{}%", d.sys_cpu_pct),
        RectF {
            x: cpu_r.x + 36.0,
            y: cpu_r.y + 7.0,
            w: cpu_r.w - 46.0,
            h: 18.0,
        },
        if cpu_high { warn } else { text1 },
        DWRITE_TEXT_ALIGNMENT_TRAILING,
    );
    paint_mini_meter(
        ctx,
        RectF {
            x: cpu_r.x + 10.0,
            y: cpu_r.y + 34.0,
            w: cpu_r.w - 20.0,
            h: 4.0,
        },
        d.sys_cpu_pct as f32 / 100.0,
        if cpu_high {
            warn
        } else {
            d2d_color(palette.on, alpha)
        },
        palette,
        alpha,
    );

    // Card 1: RAM % with sleek mini bar
    let ram_r = layout.metric_cards[1];
    fill_rr(ctx, ram_r, 15.0, d2d_color(palette.card, alpha));
    let ram_high = d.sys_ram_pct >= 85;
    draw_txt(
        ctx,
        &formats.label_sm,
        "内存",
        RectF {
            x: ram_r.x + 10.0,
            y: ram_r.y + 8.0,
            w: 32.0,
            h: 16.0,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_txt(
        ctx,
        &formats.nav_bold,
        &format!("{}%", d.sys_ram_pct),
        RectF {
            x: ram_r.x + 36.0,
            y: ram_r.y + 7.0,
            w: ram_r.w - 46.0,
            h: 18.0,
        },
        if ram_high { warn } else { text1 },
        DWRITE_TEXT_ALIGNMENT_TRAILING,
    );
    paint_mini_meter(
        ctx,
        RectF {
            x: ram_r.x + 10.0,
            y: ram_r.y + 34.0,
            w: ram_r.w - 20.0,
            h: 4.0,
        },
        d.sys_ram_pct as f32 / 100.0,
        if ram_high {
            warn
        } else {
            d2d_color(Rgba::rgb(0x64D2FF), alpha)
        },
        palette,
        alpha,
    );

    // Card 2: Stacked ↓ / ↑ live network speed
    let net_r = layout.metric_cards[2];
    fill_rr(ctx, net_r, 15.0, d2d_color(palette.card, alpha));
    let down_s = if d.sys_down_text.is_empty() {
        "↓ 0K".to_string()
    } else {
        format!("↓ {}", d.sys_down_text.trim_end_matches("/s"))
    };
    let up_s = if d.sys_up_text.is_empty() {
        "↑ 0K".to_string()
    } else {
        format!("↑ {}", d.sys_up_text.trim_end_matches("/s"))
    };
    draw_txt(
        ctx,
        &formats.label_sm,
        &down_s,
        RectF {
            x: net_r.x + 8.0,
            y: net_r.y + 7.0,
            w: net_r.w - 16.0,
            h: 16.0,
        },
        green,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.label_sm,
        &up_s,
        RectF {
            x: net_r.x + 8.0,
            y: net_r.y + 25.0,
            w: net_r.w - 16.0,
            h: 16.0,
        },
        cyan,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
}

fn paint_mini_meter(
    ctx: &ID2D1DeviceContext,
    r: RectF,
    ratio: f32,
    fill: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    palette: &Palette,
    alpha: f32,
) {
    fill_rr(ctx, r, 2.0, d2d_color(palette.track, alpha));
    let w = (r.w * ratio.clamp(0.0, 1.0)).max(3.0).min(r.w);
    fill_rr(ctx, RectF { w, ..r }, 2.0, fill);
}
