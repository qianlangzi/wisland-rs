use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use wisland_core::shape::RectF;
use wisland_core::theme::{Glyphs, Palette, kind_color};

use crate::compact::{TextFormats, d2d_color};
use crate::expanded::ExpandedRenderState;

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

#[derive(Clone, Debug)]
pub struct WeatherHourView {
    pub hour: String,
    pub glyph: char,
    pub temp: String,
}

#[derive(Clone, Debug, Default)]
pub struct WeatherPageView {
    pub city: String,
    pub temp_text: String,
    pub condition: String,
    pub glyph: char,
    pub details: String,
    pub hourly: Vec<WeatherHourView>,
}

#[derive(Clone, Debug)]
pub struct LauncherTileView {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, Default)]
pub struct M4PagesData {
    pub media_title: String,
    pub media_artist: String,
    pub media_playing: bool,
    pub media_progress: f32,
    pub launcher: Vec<LauncherTileView>,
    pub msg_counts: Vec<(String, String, usize)>,
    pub msg_history: Vec<MessageHistoryRow>,
    pub stock_subtab: usize,
    pub stocks: Vec<StockRowView>,
    pub weather: WeatherPageView,
    pub brightness_pct: u32,
    pub wifi_on: bool,
    pub bt_on: bool,
    pub clash_mode: String,
}

pub fn paint_home_page(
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
    let d = &state.m4;

    // Top row: Media card (left 68%) + Pet widget card (right 32%)
    let top_h = 136.0;
    let gap = 10.0;
    let media_w = (content.w - gap) * 0.68;
    let pet_w = content.w - gap - media_w;

    let media_r = RectF {
        x: content.x,
        y: content.y,
        w: media_w,
        h: top_h,
    };
    fill_rr(ctx, media_r, 14.0, d2d_color(palette.card, alpha));

    // Cover chip
    let cover_r = RectF {
        x: media_r.x + 14.0,
        y: media_r.y + 14.0,
        w: 54.0,
        h: 54.0,
    };
    fill_rr(ctx, cover_r, 12.0, d2d_color(palette.on, 0.82 * alpha));
    draw_txt(
        ctx,
        &formats.icon_md,
        &Glyphs::MUSIC.to_string(),
        cover_r,
        d2d_color(palette.on_fg, alpha),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    let title = if d.media_title.is_empty() {
        "暂无正在播放"
    } else {
        d.media_title.as_str()
    };
    let artist = if d.media_artist.is_empty() {
        "打开音乐或视频即可联动控制"
    } else {
        d.media_artist.as_str()
    };
    draw_txt(
        ctx,
        &formats.time_bold,
        title,
        RectF {
            x: cover_r.x + cover_r.w + 12.0,
            y: media_r.y + 16.0,
            w: media_r.w - 92.0,
            h: 24.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_txt(
        ctx,
        &formats.body_sub,
        artist,
        RectF {
            x: cover_r.x + cover_r.w + 12.0,
            y: media_r.y + 42.0,
            w: media_r.w - 92.0,
            h: 20.0,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Playback progress bar
    let prog_r = RectF {
        x: media_r.x + 14.0,
        y: media_r.y + 82.0,
        w: media_r.w - 28.0,
        h: 5.0,
    };
    fill_rr(ctx, prog_r, 2.5, d2d_color(palette.track, alpha));
    let fill_w = (prog_r.w * d.media_progress.clamp(0.0, 1.0)).max(0.0);
    if fill_w > 1.0 {
        fill_rr(
            ctx,
            RectF {
                w: fill_w,
                ..prog_r
            },
            2.5,
            d2d_color(palette.fill, alpha),
        );
    }

    // Prev / Play-Pause / Next icon strip
    let ctl_y = media_r.y + 96.0;
    let cx = media_r.x + media_r.w * 0.5;
    let play_glyph = if d.media_playing {
        Glyphs::PAUSE
    } else {
        Glyphs::PLAY
    };
    for (dx, glyph) in [(-46.0, Glyphs::PREV), (0.0, play_glyph), (46.0, Glyphs::NEXT)] {
        let br = RectF {
            x: cx + dx - 16.0,
            y: ctl_y,
            w: 32.0,
            h: 28.0,
        };
        fill_rr(ctx, br, 14.0, d2d_color(palette.hover, alpha));
        draw_txt(
            ctx,
            &formats.icon_sm,
            &glyph.to_string(),
            br,
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    // Pet card
    let pet_r = RectF {
        x: media_r.x + media_w + gap,
        y: content.y,
        w: pet_w,
        h: top_h,
    };
    fill_rr(ctx, pet_r, 14.0, d2d_color(palette.card, alpha));
    let px = pet_r.x + pet_r.w * 0.5;
    let py = pet_r.y + pet_r.h * 0.48;
    for sign in [-1.0_f32, 1.0_f32] {
        fill_rr(
            ctx,
            RectF {
                x: px + sign * 18.0 - 5.0,
                y: py - 11.0,
                w: 10.0,
                h: 22.0,
            },
            5.0,
            text1,
        );
    }
    draw_txt(
        ctx,
        &formats.body_sub,
        "Wisland",
        RectF {
            x: pet_r.x,
            y: pet_r.y + pet_r.h - 28.0,
            w: pet_r.w,
            h: 20.0,
        },
        text3,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // Bottom: Custom App Launcher strip
    let launch_r = RectF {
        x: content.x,
        y: content.y + top_h + gap,
        w: content.w,
        h: (content.h - top_h - gap).max(76.0),
    };
    fill_rr(ctx, launch_r, 14.0, d2d_color(palette.card, 0.85 * alpha));
    draw_txt(
        ctx,
        &formats.body_sub,
        "快捷启动",
        RectF {
            x: launch_r.x + 14.0,
            y: launch_r.y + 10.0,
            w: 120.0,
            h: 20.0,
        },
        text3,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let mut lx = launch_r.x + 14.0;
    for tile in d.launcher.iter().take(6) {
        let tr = RectF {
            x: lx,
            y: launch_r.y + 36.0,
            w: 88.0,
            h: 36.0,
        };
        fill_rr(ctx, tr, 10.0, d2d_color(palette.hover, alpha));
        draw_txt(
            ctx,
            &formats.body_sub,
            &tile.name,
            tr,
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        lx += 96.0;
    }
}

pub fn paint_messages_page(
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
    let d = &state.m4;

    let tiles = if d.msg_counts.is_empty() {
        vec![
            ("qq".into(), "QQ".into(), 0),
            ("wechat".into(), "微信".into(), 0),
            ("mail".into(), "邮件".into(), 0),
            ("feishu".into(), "飞书".into(), 0),
            ("dingtalk".into(), "钉钉".into(), 0),
            ("dsh".into(), "DeepSeek".into(), 0),
        ]
    } else {
        d.msg_counts.clone()
    };

    let tile_gap = 8.0;
    let tile_w = (content.w - tile_gap * 5.0) / 6.0;
    let tile_h = 68.0;
    for (i, (kind, name, count)) in tiles.iter().take(6).enumerate() {
        let tr = RectF {
            x: content.x + i as f32 * (tile_w + tile_gap),
            y: content.y,
            w: tile_w,
            h: tile_h,
        };
        fill_rr(ctx, tr, 12.0, d2d_color(palette.card, alpha));
        let dot = RectF {
            x: tr.x + (tr.w - 22.0) * 0.5,
            y: tr.y + 12.0,
            w: 22.0,
            h: 22.0,
        };
        fill_rr(ctx, dot, 11.0, d2d_color(kind_color(kind), alpha));
        let count_s = if *count > 0 {
            count.to_string()
        } else {
            String::new()
        };
        draw_txt(
            ctx,
            &formats.body_sub,
            &count_s,
            dot,
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: alpha,
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            name,
            RectF {
                x: tr.x + 4.0,
                y: tr.y + 40.0,
                w: tr.w - 8.0,
                h: 20.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    let list_r = RectF {
        x: content.x,
        y: content.y + tile_h + 10.0,
        w: content.w,
        h: (content.h - tile_h - 10.0).max(80.0),
    };
    fill_rr(ctx, list_r, 14.0, d2d_color(palette.card, 0.85 * alpha));
    if d.msg_history.is_empty() {
        draw_txt(
            ctx,
            &formats.body_medium,
            "暂无新消息记录",
            list_r,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }
    for (i, row) in d.msg_history.iter().take(4).enumerate() {
        let ry = list_r.y + 10.0 + i as f32 * 44.0;
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.title,
            RectF {
                x: list_r.x + 14.0,
                y: ry,
                w: 180.0,
                h: 20.0,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            &row.body,
            RectF {
                x: list_r.x + 14.0,
                y: ry + 20.0,
                w: list_r.w - 90.0,
                h: 18.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            &row.time_label,
            RectF {
                x: list_r.x + list_r.w - 72.0,
                y: ry,
                w: 58.0,
                h: 20.0,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
    }
}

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
    let d = &state.m4;

    let subtabs = ["自选股", "基金自选", "持仓账本", "模拟交易", "个股研究"];
    let mut sx = content.x;
    for (i, label) in subtabs.iter().enumerate() {
        let active = i == d.stock_subtab;
        let r = RectF {
            x: sx,
            y: content.y,
            w: 76.0,
            h: 26.0,
        };
        fill_rr(
            ctx,
            r,
            13.0,
            if active {
                d2d_color(palette.pill, alpha)
            } else {
                d2d_color(palette.card, 0.7 * alpha)
            },
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            label,
            r,
            if active {
                d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha)
            } else {
                text2
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        sx += 84.0;
    }

    let list_y = content.y + 36.0;
    if d.stocks.is_empty() {
        fill_rr(
            ctx,
            RectF {
                x: content.x,
                y: list_y,
                w: content.w,
                h: (content.h - 40.0).max(80.0),
            },
            14.0,
            d2d_color(palette.card, 0.8 * alpha),
        );
        draw_txt(
            ctx,
            &formats.body_medium,
            "行情加载中…",
            RectF {
                x: content.x,
                y: list_y,
                w: content.w,
                h: (content.h - 40.0).max(80.0),
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        return;
    }

    for (i, row) in d.stocks.iter().take(6).enumerate() {
        let rr = RectF {
            x: content.x,
            y: list_y + i as f32 * 44.0,
            w: content.w,
            h: 38.0,
        };
        fill_rr(ctx, rr, 10.0, d2d_color(palette.card, alpha));
        draw_txt(
            ctx,
            &formats.body_medium,
            &row.name,
            RectF {
                x: rr.x + 12.0,
                y: rr.y,
                w: 180.0,
                h: rr.h,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            &row.code,
            RectF {
                x: rr.x + 200.0,
                y: rr.y,
                w: 120.0,
                h: rr.h,
            },
            text3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.time_bold,
            &row.price,
            RectF {
                x: rr.x + rr.w - 190.0,
                y: rr.y,
                w: 92.0,
                h: rr.h,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        let pct_col = if row.is_up { palette.up } else { palette.down };
        let pill_r = RectF {
            x: rr.x + rr.w - 86.0,
            y: rr.y + 6.0,
            w: 74.0,
            h: 26.0,
        };
        fill_rr(ctx, pill_r, 8.0, d2d_color(pct_col, 0.22 * alpha));
        draw_txt(
            ctx,
            &formats.body_sub,
            &row.pct_text,
            pill_r,
            d2d_color(pct_col, alpha),
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}

pub fn paint_weather_page(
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
    let w = &state.m4.weather;

    let hero = RectF {
        x: content.x,
        y: content.y,
        w: content.w,
        h: 112.0,
    };
    fill_rr(ctx, hero, 14.0, d2d_color(palette.card, alpha));
    let city = if w.city.is_empty() { "上海" } else { w.city.as_str() };
    let temp = if w.temp_text.is_empty() { "--°" } else { w.temp_text.as_str() };
    let cond = if w.condition.is_empty() { "天气数据更新中" } else { w.condition.as_str() };
    let glyph = if w.glyph == '\0' { Glyphs::CLOUD } else { w.glyph };

    draw_txt(
        ctx,
        &formats.icon_md,
        &glyph.to_string(),
        RectF {
            x: hero.x + 18.0,
            y: hero.y + 20.0,
            w: 44.0,
            h: 44.0,
        },
        d2d_color(palette.on, alpha),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.time_bold,
        &format!("{city}  {temp}"),
        RectF {
            x: hero.x + 70.0,
            y: hero.y + 20.0,
            w: hero.w - 90.0,
            h: 32.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_txt(
        ctx,
        &formats.body_medium,
        cond,
        RectF {
            x: hero.x + 70.0,
            y: hero.y + 54.0,
            w: hero.w - 90.0,
            h: 22.0,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_txt(
        ctx,
        &formats.body_sub,
        &w.details,
        RectF {
            x: hero.x + 70.0,
            y: hero.y + 80.0,
            w: hero.w - 90.0,
            h: 20.0,
        },
        text3,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Hourly forecast strip
    let strip = RectF {
        x: content.x,
        y: content.y + 122.0,
        w: content.w,
        h: 96.0,
    };
    fill_rr(ctx, strip, 14.0, d2d_color(palette.card, 0.85 * alpha));
    if w.hourly.is_empty() {
        draw_txt(
            ctx,
            &formats.body_sub,
            "逐小时预报等待同步",
            strip,
            text3,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    } else {
        let slot_w = strip.w / (w.hourly.len().min(6) as f32);
        for (i, h) in w.hourly.iter().take(6).enumerate() {
            let sx = strip.x + i as f32 * slot_w;
            draw_txt(
                ctx,
                &formats.body_sub,
                &h.hour,
                RectF {
                    x: sx,
                    y: strip.y + 12.0,
                    w: slot_w,
                    h: 20.0,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            draw_txt(
                ctx,
                &formats.icon_sm,
                &h.glyph.to_string(),
                RectF {
                    x: sx,
                    y: strip.y + 38.0,
                    w: slot_w,
                    h: 22.0,
                },
                text2,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            draw_txt(
                ctx,
                &formats.body_medium,
                &h.temp,
                RectF {
                    x: sx,
                    y: strip.y + 64.0,
                    w: slot_w,
                    h: 22.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }
}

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
    let d = &state.m4;

    // 1. Volume slider card
    paint_slider_card(
        ctx,
        formats,
        RectF {
            x: content.x,
            y: content.y,
            w: content.w,
            h: 58.0,
        },
        Glyphs::VOLUME,
        "音量",
        state.volume_pct as f32 / 100.0,
        palette,
        alpha,
    );

    // 2. Brightness slider card
    paint_slider_card(
        ctx,
        formats,
        RectF {
            x: content.x,
            y: content.y + 68.0,
            w: content.w,
            h: 58.0,
        },
        Glyphs::SUN,
        "亮度",
        d.brightness_pct as f32 / 100.0,
        palette,
        alpha,
    );

    // 3. Radio toggles (Wi-Fi / Bluetooth) + Clash proxy mode pills
    let row_y = content.y + 138.0;
    let toggles = [
        (Glyphs::WIFI, "Wi-Fi", d.wifi_on),
        (Glyphs::BT, "蓝牙", d.bt_on),
    ];
    for (i, (glyph, label, on)) in toggles.iter().enumerate() {
        let r = RectF {
            x: content.x + i as f32 * 130.0,
            y: row_y,
            w: 120.0,
            h: 44.0,
        };
        let bg = if *on {
            d2d_color(palette.on, alpha)
        } else {
            d2d_color(palette.card, alpha)
        };
        let fg = if *on {
            d2d_color(palette.on_fg, alpha)
        } else {
            text1
        };
        fill_rr(ctx, r, 12.0, bg);
        draw_txt(
            ctx,
            &formats.icon_sm,
            &glyph.to_string(),
            RectF {
                x: r.x + 12.0,
                y: r.y,
                w: 22.0,
                h: r.h,
            },
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.body_medium,
            label,
            RectF {
                x: r.x + 38.0,
                y: r.y,
                w: r.w - 46.0,
                h: r.h,
            },
            fg,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }

    // Clash proxy mode selector
    let clash_card = RectF {
        x: content.x,
        y: row_y + 56.0,
        w: content.w,
        h: 54.0,
    };
    fill_rr(ctx, clash_card, 14.0, d2d_color(palette.card, alpha));
    draw_txt(
        ctx,
        &formats.body_medium,
        "Clash 代理模式",
        RectF {
            x: clash_card.x + 14.0,
            y: clash_card.y,
            w: 150.0,
            h: clash_card.h,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let modes = [("rule", "规则"), ("global", "全局"), ("direct", "直连")];
    for (i, (key, label)) in modes.iter().enumerate() {
        let active = d.clash_mode.eq_ignore_ascii_case(key);
        let mr = RectF {
            x: clash_card.x + clash_card.w - 236.0 + i as f32 * 76.0,
            y: clash_card.y + 11.0,
            w: 68.0,
            h: 32.0,
        };
        fill_rr(
            ctx,
            mr,
            10.0,
            if active {
                d2d_color(palette.pill, alpha)
            } else {
                d2d_color(palette.hover, alpha)
            },
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            label,
            mr,
            if active {
                d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha)
            } else {
                text1
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}

fn paint_slider_card(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    card: RectF,
    glyph: char,
    label: &str,
    value: f32,
    palette: &Palette,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    fill_rr(ctx, card, 14.0, d2d_color(palette.card, alpha));
    draw_txt(
        ctx,
        &formats.icon_sm,
        &glyph.to_string(),
        RectF {
            x: card.x + 14.0,
            y: card.y,
            w: 22.0,
            h: card.h,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.body_medium,
        label,
        RectF {
            x: card.x + 40.0,
            y: card.y,
            w: 52.0,
            h: card.h,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let bar_x = card.x + 100.0;
    let bar_w = (card.w - 160.0).max(60.0);
    let bar_y = card.y + (card.h - 7.0) * 0.5;
    fill_rr(
        ctx,
        RectF {
            x: bar_x,
            y: bar_y,
            w: bar_w,
            h: 7.0,
        },
        3.5,
        d2d_color(palette.track, alpha),
    );
    let fw = (bar_w * value.clamp(0.0, 1.0)).max(0.0);
    if fw > 1.0 {
        fill_rr(
            ctx,
            RectF {
                x: bar_x,
                y: bar_y,
                w: fw,
                h: 7.0,
            },
            3.5,
            d2d_color(palette.fill, alpha),
        );
    }
    let pct = format!("{}%", (value.clamp(0.0, 1.0) * 100.0).round() as u32);
    draw_txt(
        ctx,
        &formats.body_sub,
        &pct,
        RectF {
            x: card.x + card.w - 52.0,
            y: card.y,
            w: 38.0,
            h: card.h,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_TRAILING,
    );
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
