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
use crate::compact::{TextFormats, d2d_color, paint_pet_eyes};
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
    pub stock_details: [Vec<String>; 4],
    pub weather: WeatherPageView,
    pub brightness_pct: u32,
    pub wifi_on: bool,
    pub bt_on: bool,
    pub clash_mode: String,
}

pub(crate) fn media_timeline(content: RectF, media_width: f32) -> RectF {
    RectF {
        x: content.x + 10.0,
        y: content.y + 92.0,
        w: (media_width - 20.0).max(1.0),
        h: 4.0,
    }
}

/// HomePage matching `wisland/ui/pages/home.py`:
/// 3-column glass-embedded top row (MediaCard 200px | PetWidget flex | 2x2 Action grid 150px)
/// + frameless bottom LaunchStrip (44x44 icon tiles).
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

    // --- 1. Left Column: MediaCard (w=200, h=156, no card background) ---
    let media_w = 200.0;
    let media_cx = content.x + media_w * 0.5;

    // Cover 58x58 rounded 13px centered at top
    let cover_r = RectF {
        x: media_cx - 29.0,
        y: content.y + 6.0,
        w: 58.0,
        h: 58.0,
    };
    fill_rr(
        ctx,
        cover_r,
        13.0,
        d2d_color(palette.card, (1.6 * alpha).min(1.0)),
    );
    draw_txt(
        ctx,
        &formats.icon_lg,
        &Glyphs::MUSIC.to_string(),
        cover_r,
        d2d_color(palette.text, 0.65 * alpha),
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // Title · Artist overlapping bottom edge of cover with 4-way shadow for legibility
    let label = if d.media_title.is_empty() {
        "未在播放".to_string()
    } else if d.media_artist.is_empty() {
        d.media_title.clone()
    } else {
        format!("{} · {}", d.media_title, d.media_artist)
    };
    let title_r = RectF {
        x: content.x + 4.0,
        y: cover_r.y + cover_r.h - 10.0,
        w: media_w - 8.0,
        h: 24.0,
    };
    let shadow_col = if palette.dark {
        d2d_color(Rgba::new(0, 0, 0, 120), alpha)
    } else {
        d2d_color(Rgba::new(255, 255, 255, 170), alpha)
    };
    for (dx, dy) in [(0.0, 1.0), (1.0, 0.0), (-1.0, 0.0), (0.0, -1.0)] {
        draw_txt(
            ctx,
            &formats.title_sm,
            &label,
            RectF {
                x: title_r.x + dx,
                y: title_r.y + dy,
                ..title_r
            },
            shadow_col,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    draw_txt(
        ctx,
        &formats.title_sm,
        &label,
        title_r,
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // Progress bar (h=4) + timestamps underneath
    let prog_r = media_timeline(content, media_w);
    fill_rr(ctx, prog_r, 2.0, d2d_color(palette.track, alpha));
    let fill_w = (prog_r.w * d.media_progress.clamp(0.0, 1.0)).max(0.0);
    if fill_w > 1.0 {
        fill_rr(
            ctx,
            RectF {
                w: fill_w.max(4.0),
                ..prog_r
            },
            2.0,
            d2d_color(palette.text, 0.85 * alpha),
        );
    }
    draw_txt(
        ctx,
        &formats.label_sm,
        if d.media_title.is_empty() {
            "--:--"
        } else {
            "00:00"
        },
        RectF {
            x: prog_r.x,
            y: prog_r.y + 6.0,
            w: 50.0,
            h: 13.0,
        },
        text3,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Prev (34) / Play-Pause (40 filled circle) / Next (34)
    let ctl_y = content.y + 114.0;
    let play_glyph = if d.media_playing {
        Glyphs::PAUSE
    } else {
        Glyphs::PLAY
    };
    // Play filled circle
    fill_circle(
        ctx,
        media_cx,
        ctl_y + 20.0,
        20.0,
        d2d_color(palette.card, (1.25 * alpha).min(1.0)),
    );
    draw_txt(
        ctx,
        &formats.icon_md,
        &Glyphs::PREV.to_string(),
        RectF {
            x: media_cx - 44.0 - 17.0,
            y: ctl_y + 3.0,
            w: 34.0,
            h: 34.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.icon_lg,
        &play_glyph.to_string(),
        RectF {
            x: media_cx - 20.0,
            y: ctl_y,
            w: 40.0,
            h: 40.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.icon_md,
        &Glyphs::NEXT.to_string(),
        RectF {
            x: media_cx + 44.0 - 17.0,
            y: ctl_y + 3.0,
            w: 34.0,
            h: 34.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // --- 2. Center Column: PetWidget (large glowing eyes directly on glass) ---
    let right_w = 150.0;
    let pet_x = content.x + media_w + 12.0;
    let pet_w = (content.w - media_w - right_w - 24.0).max(80.0);
    paint_pet_eyes(
        ctx,
        pet_x + pet_w * 0.5,
        content.y + 76.0,
        2.15,
        (0.0, 0.0),
        0.0,
        0.0,
        palette,
        alpha,
    );

    // --- 3. Right Column: 2x2 Action Grid (w=150, frameless hoverable tiles) ---
    let grid_x = content.x + content.w - right_w;
    let grid_y = content.y + 14.0;
    let cell_w = 71.0;
    let cell_h = 58.0;
    let actions = [
        (Glyphs::UNPIN, "保持展开", false),
        (Glyphs::POINTER, "可穿透", false),
        (
            if state.volume_pct == 0 {
                Glyphs::MUTE
            } else {
                Glyphs::VOLUME
            },
            if state.volume_pct == 0 {
                "已静音"
            } else {
                "静音"
            },
            state.volume_pct == 0,
        ),
        (Glyphs::GEAR, "设置", state.settings.open),
    ];
    for (i, &(glyph, title, active)) in actions.iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let r = RectF {
            x: grid_x + col * (cell_w + 8.0),
            y: grid_y + row * (cell_h + 8.0),
            w: cell_w,
            h: cell_h,
        };
        if active {
            fill_rr(ctx, r, 16.0, d2d_color(palette.hover, alpha));
        }
        let fg = if active {
            d2d_color(palette.on, alpha)
        } else {
            d2d_color(palette.text, 0.9 * alpha)
        };
        let sub_fg = if active {
            d2d_color(palette.on, alpha)
        } else {
            text2
        };
        draw_txt(
            ctx,
            &formats.icon_lg,
            &glyph.to_string(),
            RectF {
                x: r.x,
                y: r.y + 6.0,
                w: r.w,
                h: 26.0,
            },
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            title,
            RectF {
                x: r.x,
                y: r.y + 32.0,
                w: r.w,
                h: 18.0,
            },
            sub_fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    // --- 4. Bottom Row: LaunchStrip (44x44 frameless icon tiles) ---
    let ly = content.y + 166.0;
    let add_r = RectF {
        x: content.x,
        y: ly,
        w: 44.0,
        h: 44.0,
    };
    stroke_rr(ctx, add_r, 12.0, d2d_color(palette.text, palette.t3 * alpha), 1.0);
    draw_txt(
        ctx,
        &formats.icon_md,
        &Glyphs::ADD.to_string(),
        add_r,
        text2,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    let mut lx = content.x + 50.0;
    for tile in d.launcher.iter().take(10) {
        let tr = RectF {
            x: lx,
            y: ly,
            w: 44.0,
            h: 44.0,
        };
        fill_rr(ctx, tr, 12.0, d2d_color(palette.card, 0.75 * alpha));
        let initial: String = tile.name.chars().take(1).collect();
        draw_txt(
            ctx,
            &formats.time_bold,
            if initial.is_empty() { "?" } else { &initial },
            tr,
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        lx += 50.0;
    }
}

/// MessagesPage matching `wisland/ui/pages/home.py::MessagesPage`:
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
            x: r.x + 12.0,
            y: r.y + 12.0,
            w: 30.0,
            h: 30.0,
        };
        paint_kind_icon(ctx, brands, icon_r, kind, alpha);
        draw_txt(
            ctx,
            &formats.nav_bold,
            name,
            RectF {
                x: icon_r.x + icon_r.w + 8.0,
                y: icon_r.y,
                w: (r.w - 56.0).max(20.0),
                h: 30.0,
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

    // Action row: '+' button + '全部已读' pill on the right
    let bar_y = content.y + 92.0;
    let clear_r = RectF {
        x: content.x + content.w - 86.0,
        y: bar_y + 1.0,
        w: 86.0,
        h: 26.0,
    };
    fill_rr(ctx, clear_r, 13.0, d2d_color(palette.card, alpha));
    draw_txt(
        ctx,
        &formats.body_sub,
        "全部已读",
        clear_r,
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    let add_r = RectF {
        x: clear_r.x - 34.0,
        y: bar_y,
        w: 28.0,
        h: 28.0,
    };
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
    let pill_fg = d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha);
    let w = &state.m4.weather;

    let city = if w.city.is_empty() {
        "上海"
    } else {
        w.city.as_str()
    };
    let temp = if w.temp_text.is_empty() {
        "--°"
    } else {
        w.temp_text.as_str()
    };
    let glyph = if w.glyph == '\0' {
        Glyphs::CLOUD
    } else {
        w.glyph
    };

    // 1. Top CityChip + Refresh icon
    let chip_w = (city.chars().count() as f32 * 13.0 + temp.chars().count() as f32 * 8.0 + 54.0)
        .clamp(108.0, 220.0);
    let chip_r = RectF {
        x: content.x,
        y: content.y,
        w: chip_w,
        h: 30.0,
    };
    fill_rr(ctx, chip_r, 15.0, d2d_color(palette.pill, alpha));
    draw_txt(
        ctx,
        &formats.icon_sm,
        &glyph.to_string(),
        RectF {
            x: chip_r.x + 8.0,
            y: chip_r.y,
            w: 18.0,
            h: chip_r.h,
        },
        pill_fg,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.nav_bold,
        &format!("{city}  {temp}"),
        RectF {
            x: chip_r.x + 28.0,
            y: chip_r.y,
            w: chip_r.w - 38.0,
            h: chip_r.h,
        },
        pill_fg,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    fill_circle(
        ctx,
        chip_r.x + chip_r.w - 7.0,
        chip_r.y + 7.0,
        2.5,
        d2d_color(palette.on, alpha),
    );
    draw_txt(
        ctx,
        &formats.icon_sm,
        &Glyphs::REFRESH.to_string(),
        RectF {
            x: content.x + content.w - 28.0,
            y: content.y + 1.0,
            w: 28.0,
            h: 28.0,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // 2. Middle row: Left hero temperature + Right 5-day range bars (w=250)
    let mid_y = content.y + 40.0;
    let daily_w = 250.0;
    let left_w = (content.w - daily_w - 16.0).max(160.0);

    draw_txt(
        ctx,
        &formats.icon_hero,
        &glyph.to_string(),
        RectF {
            x: content.x,
            y: mid_y,
            w: 52.0,
            h: 56.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );
    draw_txt(
        ctx,
        &formats.temp_hero,
        temp,
        RectF {
            x: content.x + 56.0,
            y: mid_y - 2.0,
            w: left_w - 56.0,
            h: 58.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let cond = if w.condition.is_empty() {
        "同步实时天气中…"
    } else {
        w.condition.as_str()
    };
    draw_txt(
        ctx,
        &formats.title_sm,
        cond,
        RectF {
            x: content.x + 4.0,
            y: mid_y + 62.0,
            w: left_w,
            h: 22.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let details = if w.details.is_empty() {
        city
    } else {
        w.details.as_str()
    };
    draw_txt(
        ctx,
        &formats.body_sub,
        details,
        RectF {
            x: content.x + 4.0,
            y: mid_y + 88.0,
            w: left_w,
            h: 20.0,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Right 5-day forecast bars matching info.py::Daily (blue #5ac8fa -> orange #ff9f0a gradient)
    let daily_x = content.x + content.w - daily_w;
    let rh = 24.0;
    let base_temp: i32 = w
        .temp_text
        .trim_end_matches('°')
        .parse::<f32>()
        .map(|v| v.round() as i32)
        .unwrap_or(20);
    let days = [
        ("今天", base_temp - 4, base_temp + 3, 0.12_f32, 0.88_f32),
        ("明天", base_temp - 3, base_temp + 4, 0.18, 0.94),
        ("后天", base_temp - 5, base_temp + 2, 0.05, 0.78),
        ("大后天", base_temp - 4, base_temp + 3, 0.14, 0.85),
        ("第五天", base_temp - 2, base_temp + 5, 0.25, 1.0),
    ];
    for (k, &(label, lo, hi, f0, f1)) in days.iter().enumerate() {
        let ry = mid_y + k as f32 * rh;
        draw_txt(
            ctx,
            &formats.body_medium,
            label,
            RectF {
                x: daily_x,
                y: ry,
                w: 44.0,
                h: rh,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        draw_txt(
            ctx,
            &formats.icon_sm,
            &glyph.to_string(),
            RectF {
                x: daily_x + 44.0,
                y: ry,
                w: 24.0,
                h: rh,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            &format!("{lo}°"),
            RectF {
                x: daily_x + 70.0,
                y: ry,
                w: 30.0,
                h: rh,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        let bx = daily_x + 108.0;
        let bw = daily_w - 108.0 - 38.0;
        let by = ry + rh * 0.5 - 2.5;
        fill_rr(
            ctx,
            RectF {
                x: bx,
                y: by,
                w: bw,
                h: 5.0,
            },
            2.5,
            d2d_color(palette.track, alpha),
        );
        fill_rr_linear_grad(
            ctx,
            RectF {
                x: bx + bw * f0,
                y: by,
                w: (bw * (f1 - f0)).max(8.0),
                h: 5.0,
            },
            2.5,
            bx,
            bx + bw,
            d2d_color(Rgba::rgb(0x5ac8fa), alpha),
            d2d_color(Rgba::rgb(0xff9f0a), alpha),
        );
        draw_txt(
            ctx,
            &formats.body_sub,
            &format!("{hi}°"),
            RectF {
                x: daily_x + daily_w - 32.0,
                y: ry,
                w: 32.0,
                h: rh,
            },
            text1,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
    }

    // 3. Bottom Hourly strip (frameless, directly on glass)
    let hour_y = content.y + 186.0;
    let count = w.hourly.len().min(8);
    if count > 0 {
        let cw = content.w / count as f32;
        for (i, h) in w.hourly.iter().take(count).enumerate() {
            let hx = content.x + i as f32 * cw;
            draw_txt(
                ctx,
                &formats.label_sm,
                &h.hour,
                RectF {
                    x: hx,
                    y: hour_y,
                    w: cw,
                    h: 18.0,
                },
                text3,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            draw_txt(
                ctx,
                &formats.icon_md,
                &h.glyph.to_string(),
                RectF {
                    x: hx,
                    y: hour_y + 22.0,
                    w: cw,
                    h: 24.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            draw_txt(
                ctx,
                &formats.nav_bold,
                &h.temp,
                RectF {
                    x: hx,
                    y: hour_y + 48.0,
                    w: cw,
                    h: 20.0,
                },
                text1,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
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

    let right_w = 270.0;
    let left_w = (content.w - right_w - 10.0).max(200.0);

    // 1. Thick pill Volume slider (h=38, r=19)
    let vol_r = RectF {
        x: content.x,
        y: content.y,
        w: left_w,
        h: 38.0,
    };
    let vol_glyph = if state.volume_pct == 0 {
        Glyphs::MUTE
    } else if state.volume_pct < 34 {
        Glyphs::VOLUME_LOW
    } else {
        Glyphs::VOLUME
    };
    paint_thick_slider(
        ctx,
        formats,
        vol_r,
        vol_glyph,
        state.volume_pct as f32 / 100.0,
        &format!("{}%", state.volume_pct),
        palette,
        alpha,
    );

    // 2. Thick pill Brightness slider (h=38, r=19)
    let bri_r = RectF {
        x: content.x,
        y: content.y + 44.0,
        w: left_w,
        h: 38.0,
    };
    paint_thick_slider(
        ctx,
        formats,
        bri_r,
        Glyphs::SUN,
        d.brightness_pct as f32 / 100.0,
        &format!("{}%", d.brightness_pct),
        palette,
        alpha,
    );

    // 3. Clash Verge Card (h=92, r=18)
    let clash_r = RectF {
        x: content.x,
        y: content.y + 88.0,
        w: left_w,
        h: 92.0,
    };
    fill_rr(ctx, clash_r, 18.0, d2d_color(palette.card, alpha));
    draw_txt(
        ctx,
        &formats.nav_bold,
        "Clash Verge",
        RectF {
            x: clash_r.x + 14.0,
            y: clash_r.y + 10.0,
            w: 120.0,
            h: 24.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    draw_txt(
        ctx,
        &formats.icon_sm,
        &Glyphs::OPEN.to_string(),
        RectF {
            x: clash_r.x + clash_r.w - 36.0,
            y: clash_r.y + 10.0,
            w: 24.0,
            h: 24.0,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    );

    // Segmented mode selector (w=168, h=28, r=14)
    let seg_r = RectF {
        x: clash_r.x + 14.0,
        y: clash_r.y + 48.0,
        w: 168.0,
        h: 28.0,
    };
    fill_rr(ctx, seg_r, 14.0, d2d_color(palette.track, alpha));
    for (i, (key, label)) in [("rule", "规则"), ("global", "全局"), ("direct", "直连")]
        .iter()
        .enumerate()
    {
        let active = d.clash_mode.eq_ignore_ascii_case(key);
        let item_r = RectF {
            x: seg_r.x + i as f32 * 56.0,
            y: seg_r.y,
            w: 56.0,
            h: seg_r.h,
        };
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

    // 4. Right Column: 2x2 Tile Grid (w=270, each tile 131x72, r=18)
    let gx = content.x + content.w - right_w;
    let gy = content.y + ((content.h - 152.0) * 0.5).max(0.0);
    let tw = 131.0;
    let th = 72.0;
    let tiles = [
        (
            Glyphs::WIFI,
            "WLAN",
            if d.wifi_on { "已开启" } else { "已关闭" },
            d.wifi_on,
        ),
        (
            Glyphs::BT,
            "蓝牙",
            if d.bt_on { "已开启" } else { "已关闭" },
            d.bt_on,
        ),
        (
            Glyphs::GLOBE,
            "系统代理",
            if !d.clash_mode.is_empty() && !d.clash_mode.eq_ignore_ascii_case("direct") {
                "127.0.0.1"
            } else {
                "已关闭"
            },
            !d.clash_mode.is_empty() && !d.clash_mode.eq_ignore_ascii_case("direct"),
        ),
        (Glyphs::BOLT, "TUN 模式", "已就绪", false),
    ];
    for (i, &(glyph, title, sub, on)) in tiles.iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let r = RectF {
            x: gx + col * (tw + 8.0),
            y: gy + row * (th + 8.0),
            w: tw,
            h: th,
        };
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
                y: r.y + 16.0,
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
                y: r.y + 38.0,
                w: r.w - 56.0,
                h: 18.0,
            },
            text2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }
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

fn stroke_rr(ctx: &ID2D1DeviceContext, r: RectF, radius: f32, color: D2D1_COLOR_F, width: f32) {
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.x + 0.5,
            top: r.y + 0.5,
            right: r.x + r.w - 0.5,
            bottom: r.y + r.h - 0.5,
        },
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(b) = ctx.CreateSolidColorBrush(&color, None) {
            ctx.DrawRoundedRectangle(&rr, &b, width, None);
        }
    }
}

fn fill_circle(ctx: &ID2D1DeviceContext, cx: f32, cy: f32, radius: f32, color: D2D1_COLOR_F) {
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
fn fill_rr_linear_grad(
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

fn draw_txt(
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
