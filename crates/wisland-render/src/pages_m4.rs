use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
    D2D1_COLOR_SPACE_SRGB, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Glyphs, Palette, Rgba, kind_color};

use crate::brand::{BrandIcons, paint_kind_icon};
use crate::compact::{TextFormats, d2d_color};
use crate::expanded::ExpandedRenderState;
use crate::weather_view::{WeatherAction, WeatherCityView, WeatherPageView};

#[derive(Clone, Debug)]
pub struct StockRowView {
    pub code: String,
    pub name: String,
    pub price: String,
    pub pct_text: String,
    pub is_up: bool,
}

#[derive(Clone, Debug)]
pub struct MessageHistoryRow {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub time_label: String,
}

#[derive(Clone, Debug, Default)]
pub struct M4PagesData {
    pub msg_counts: Vec<(String, String, usize)>,
    pub msg_history: Vec<MessageHistoryRow>,
    pub stock_subtab: usize,
    pub stocks: Vec<StockRowView>,
    pub stock_details: [Vec<String>; 4],
    pub weather: WeatherPageView,
    pub weather_cities: Vec<WeatherCityView>,
    pub weather_selected: usize,
    pub weather_hover: Option<WeatherAction>,
    pub weather_status: String,
    pub volume_muted: bool,
    pub brightness_pct: Option<u32>,
    pub wifi_on: bool,
    pub wifi_available: bool,
    pub bt_on: bool,
    pub bt_available: bool,
    pub clash_ok: bool,
    pub clash_mode: String,
    pub clash_tun: bool,
    pub clash_sysproxy: bool,
    pub clash_speed: String,
    pub clash_node: String,
    pub clash_sub_used: u64,
    pub clash_sub_total: u64,
}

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
}

#[derive(Clone, Copy, Debug)]
pub struct ControlsLayout {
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
        let tw = 131.0;
        let th = 68.0;
        let gy = content.y + ((content.h - (th * 2.0 + 8.0)) * 0.5).max(0.0);
        let tiles = std::array::from_fn(|i| RectF {
            x: gx + (i % 2) as f32 * (tw + 8.0),
            y: gy + (i / 2) as f32 * (th + 8.0),
            w: tw,
            h: th,
        });
        Self {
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

    pub fn hit(&self, pt: wisland_core::shape::PointF, d: &M4PagesData) -> Option<ControlAction> {
        let hit = |r: RectF| pt.x >= r.x && pt.x < r.x + r.w && pt.y >= r.y && pt.y < r.y + r.h;
        if hit(self.vol_icon) {
            return Some(ControlAction::VolumeMute);
        }
        if hit(self.vol_slider) && self.vol_slider.w > 1.0 {
            let ratio = ((pt.x - self.vol_slider.x) / self.vol_slider.w).clamp(0.0, 1.0);
            return Some(ControlAction::Volume(ratio));
        }
        if hit(self.bri_slider) && self.bri_slider.w > 1.0 && d.brightness_pct.is_some() {
            let ratio = ((pt.x - self.bri_slider.x) / self.bri_slider.w).clamp(0.0, 1.0);
            return Some(ControlAction::Brightness(ratio));
        }
        if hit(self.clash_open) {
            return Some(ControlAction::ClashOpen);
        }
        if d.clash_ok {
            for (mode, r) in self.clash_modes {
                if hit(r) {
                    return Some(ControlAction::ClashMode(mode));
                }
            }
            if hit(self.clash_node) {
                return Some(ControlAction::ClashNodeMenu);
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

pub(crate) fn message_actions(content: RectF) -> (RectF, RectF) {
    let y = content.y + 92.0;
    let clear = RectF {
        x: content.x + content.w - 86.0,
        y: y + 1.0,
        w: 86.0,
        h: 26.0,
    };
    (
        RectF {
            x: clear.x - 34.0,
            y,
            w: 28.0,
            h: 28.0,
        },
        clear,
    )
}

/// Top AppTile row (h=84, r=18, 30x30 brand PNG chip, 22px bold count)
/// + action bar (+ & 全部已读) + HistoryList (h=30 per row, 18x18 brand PNG chip).
pub fn paint_messages_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    brands: &BrandIcons,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    let count = state.m4.msg_counts.len().clamp(1, 6);
    let gap = 8.0;
    let slot = (content.w - gap * (count as f32 - 1.0)) / count as f32;
    for (i, (kind, name, unread)) in state.m4.msg_counts.iter().take(6).enumerate() {
        let r = RectF {
            x: content.x + i as f32 * (slot + gap),
            y: content.y,
            w: slot,
            h: 84.0,
        };
        fill_rr(ctx, r, 18.0, d2d_color(palette.card, alpha));
        let icon_r = RectF {
            x: r.x + 8.0,
            y: r.y + 12.0,
            w: 26.0,
            h: 26.0,
        };
        paint_kind_icon(ctx, brands, icon_r, kind, alpha);
        draw_txt(
            ctx,
            if kind == "dsh" {
                &formats.body_sub
            } else {
                &formats.nav_bold
            },
            name,
            RectF {
                x: icon_r.x + icon_r.w + 5.0,
                y: icon_r.y,
                w: (r.w - 44.0).max(20.0),
                h: 26.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        let col = if *unread > 0 {
            d2d_color(kind_color(kind), alpha)
        } else {
            text3
        };
        draw_txt(
            ctx,
            &formats.num_big,
            &unread.to_string(),
            RectF {
                x: r.x + 14.0,
                y: r.y + 46.0,
                w: r.w - 28.0,
                h: 30.0,
            },
            col,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        if let Some(last) = state.m4.msg_history.iter().find(|h| h.kind == *kind) {
            draw_txt(
                ctx,
                &formats.label_sm,
                &last.time_label,
                RectF {
                    x: r.x + 14.0,
                    y: r.y + 46.0,
                    w: r.w - 26.0,
                    h: 30.0,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        }
    }

    let (add_r, clear_r) = message_actions(content);
    fill_rr(ctx, clear_r, 13.0, d2d_color(palette.card, alpha));
    draw_txt(
        ctx,
        &formats.body_sub,
        "全部已读",
        clear_r,
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.icon_sm,
        &Glyphs::ADD.to_string(),
        add_r,
        text2,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // History list (h=30 per row, directly on glass)
    let list_y = content.y + 126.0;
    if state.m4.msg_history.is_empty() {
        draw_txt(
            ctx,
            &formats.body_sub,
            "暂无",
            RectF {
                x: content.x,
                y: list_y,
                w: content.w,
                h: (content.h - 126.0).max(40.0),
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    let mut y = list_y;
    for row in state.m4.msg_history.iter().take(6) {
        if y + 30.0 > content.y + content.h + 2.0 {
            break;
        }
        paint_kind_icon(
            ctx,
            brands,
            RectF {
                x: content.x + 3.0,
                y: y + 6.0,
                w: 18.0,
                h: 18.0,
            },
            &row.kind,
            alpha,
        );
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.title,
            RectF {
                x: content.x + 26.0,
                y,
                w: 76.0,
                h: 30.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.body,
            RectF {
                x: content.x + 104.0,
                y,
                w: (content.w - 172.0).max(60.0),
                h: 30.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            &row.time_label,
            RectF {
                x: content.x + content.w - 64.0,
                y,
                w: 60.0,
                h: 30.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        y += 30.0;
    }
}

/// StocksPage matching `wisland/ui/pages/info.py::StocksPage` & `StockList`.
pub fn paint_stocks_page(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);
    let pill_fg = d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha);

    // Top sub-tabs strip matching segmented pill aesthetic
    let tabs = ["自选股", "基金盯盘", "持仓账本", "模拟交易", "个股研究"];
    let track_r = RectF {
        x: content.x,
        y: content.y,
        w: 5.0 * 84.0 - 8.0,
        h: 26.0,
    };
    fill_rr(ctx, track_r, 13.0, d2d_color(palette.track, alpha));
    let mut x = content.x;
    for (i, lbl) in tabs.iter().enumerate() {
        let active = state.m4.stock_subtab == i;
        let r = RectF {
            x,
            y: content.y,
            w: 76.0,
            h: 26.0,
        };
        if active {
            fill_rr(ctx, r, 13.0, d2d_color(palette.pill, alpha));
        }
        draw_txt(
            ctx,
            &formats.body_sub,
            lbl,
            r,
            if active { pill_fg } else { text2 },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        x += 84.0;
    }

    if let Some((action_r, label)) = stock_action(content, state.m4.stock_subtab) {
        fill_rr(ctx, action_r, 13.0, d2d_color(palette.card, alpha));
        draw_txt(
            ctx,
            &formats.body_sub,
            label,
            action_r,
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let list_y = content.y + 34.0;
    if state.m4.stock_subtab > 0 {
        let detail_idx = state.m4.stock_subtab - 1;
        let lines = state
            .m4
            .stock_details
            .get(detail_idx)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        if lines.is_empty() {
            let empty_r = RectF {
                x: content.x,
                y: list_y,
                w: content.w,
                h: (content.h - 38.0).max(80.0),
            };
            fill_rr(ctx, empty_r, 16.0, d2d_color(palette.card, 0.75 * alpha));
            draw_txt(
                ctx,
                &formats.body_medium,
                "暂无数据，请配置基金或自选股后自动刷新",
                empty_r,
                text3,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            return;
        }
        let mut y = list_y;
        for line in lines.iter().take(7) {
            let r = RectF {
                x: content.x,
                y,
                w: content.w,
                h: 36.0,
            };
            if r.y + r.h > content.y + content.h + 2.0 {
                break;
            }
            fill_rr(ctx, r, 12.0, d2d_color(palette.card, 0.78 * alpha));
            draw_txt(
                ctx,
                &formats.body_medium,
                line,
                RectF {
                    x: r.x + 12.0,
                    y: r.y,
                    w: r.w - 24.0,
                    h: r.h,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            y += 42.0;
        }
        return;
    }

    if state.m4.stocks.is_empty() {
        draw_txt(
            ctx,
            &formats.body_sub,
            "自选为空，在设置中添加股票代码即可显示实时行情",
            RectF {
                x: content.x,
                y: list_y,
                w: content.w,
                h: (content.h - 38.0).max(80.0),
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    // StockList rows (h=36, translucent pct pill alpha=46/255 matching info.py:76-105)
    let mut y = list_y;
    for row in state.m4.stocks.iter().take(8) {
        if y + 36.0 > content.y + content.h + 2.0 {
            break;
        }
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.name,
            RectF {
                x: content.x + 12.0,
                y,
                w: 144.0,
                h: 36.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.label_sm,
            &row.code,
            RectF {
                x: content.x + 156.0,
                y,
                w: 110.0,
                h: 36.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.title_sm,
            &row.price,
            RectF {
                x: content.x + content.w - 210.0,
                y,
                w: 110.0,
                h: 36.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );

        let pct_rgba = if row.is_up { palette.up } else { palette.down };
        let pill_r = RectF {
            x: content.x + content.w - 88.0,
            y: y + 7.0,
            w: 78.0,
            h: 22.0,
        };
        let bg = Rgba::new(pct_rgba.r, pct_rgba.g, pct_rgba.b, 46);
        fill_rr(ctx, pill_r, 11.0, d2d_color(bg, alpha));
        draw_txt(
            ctx,
            &formats.nav_bold,
            &row.pct_text,
            pill_r,
            d2d_color(pct_rgba, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        y += 36.0;
    }
}

pub(crate) fn stock_action(content: RectF, tab: usize) -> Option<(RectF, &'static str)> {
    let label = match tab {
        1 => "更新基金",
        2 => "刷新账本",
        3 => "运行模拟",
        4 => "生成研报",
        _ => return None,
    };
    Some((
        RectF {
            x: content.x + content.w - 92.0,
            y: content.y,
            w: 92.0,
            h: 26.0,
        },
        label,
    ))
}

/// WeatherPage matching `wisland/ui/pages/info.py::WeatherPage`:
/// Top city chip strip + left hero 44px light temp & facts + right 5-day gradient bars + bottom hourly row.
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
    draw_txt(
        ctx,
        &formats.nav_bold,
        if d.clash_ok {
            "Clash Verge"
        } else {
            "Clash 未运行"
        },
        RectF {
            x: clash_r.x + 14.0,
            y: clash_r.y + 8.0,
            w: 112.0,
            h: 26.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    if d.clash_ok && !d.clash_speed.is_empty() {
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

    // Segmented mode selector (frameless track, active pill only — matches Image 1)
    for ((key, item_r), label) in layout
        .clash_modes
        .into_iter()
        .zip(["规则", "全局", "直连"])
    {
        let active = d.clash_ok && d.clash_mode.eq_ignore_ascii_case(key);
        if active {
            fill_rr(ctx, item_r, 14.0, d2d_color(palette.pill, alpha));
        }
        draw_txt(
            ctx,
            &formats.body_sub,
            label,
            item_r,
            if active { pill_fg } else { text2 },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    // Current node pill button on the right of the Clash card
    let node_r = layout.clash_node;
    fill_rr(ctx, node_r, 14.0, d2d_color(palette.hover, alpha));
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
    let node_label = if d.clash_ok && !d.clash_node.is_empty() {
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
            RectF {
                w: fill_w,
                ..bar_r
            },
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
            if d.clash_tun { "已开启" } else { "已关闭" },
            d.clash_tun,
        ),
    ];
    for ((glyph, title, sub, on), r) in tiles.into_iter().zip(layout.tiles) {
        fill_rr(ctx, r, 18.0, d2d_color(palette.card, alpha));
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
    let fill_w = (r.w * ratio).max(r.h);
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
        if let Ok(b) = ctx.CreateSolidColorBrush(&color, None) {
            ctx.FillRoundedRectangle(&rr, &b);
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
        if let Ok(b) = ctx.CreateSolidColorBrush(&color, None) {
            ctx.FillEllipse(&el, &b);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_rr_linear_grad(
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
        if let Ok(sc) = ctx.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: x0, y: r.y },
                endPoint: D2D_POINT_2F { x: x1, y: r.y },
            };
            if let Ok(gb) = ctx.CreateLinearGradientBrush(&props, None, &sc) {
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
