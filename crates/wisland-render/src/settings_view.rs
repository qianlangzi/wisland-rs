use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    IDWriteTextFormat,
};
use wisland_core::shape::{PointF, RectF};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use crate::compact::{TextFormats, d2d_color};

use crate::brand::BrandIcons;
use windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};

pub const SETTINGS_W: f32 = 980.0;
pub const SETTINGS_H: f32 = 690.0;
pub const SETTINGS_SIDE_W: f32 = 224.0;
const HEADER: f32 = 66.0;
const FOOTER: f32 = 64.0;
const ROW_H: f32 = 61.0;

pub const SETTINGS_CATEGORIES: &[(&str, &str, char, u32)] = &[
    ("look", "外观与交互", Glyphs::EYE, 0x3B82F6),
    ("hotkeys", "全局热键", Glyphs::BOLT, 0xF59E0B),
    ("media", "媒体与歌词", Glyphs::MUSIC, 0xEC4899),
    ("notify", "消息与邮件", Glyphs::MESSAGE, 0x10B981),
    ("stocks", "股票", Glyphs::STOCK, 0xEF4444),
    ("weather", "天气", Glyphs::CLOUD, 0x0EA5E9),
    ("translate", "翻译", Glyphs::TRANSLATE, 0x8B5CF6),
    ("live", "实时字幕", Glyphs::MUSIC, 0x14B8A6),
    ("launcher", "剪贴板与启动器", Glyphs::CLIP, 0xF97316),
    ("knowledge", "知识收集", Glyphs::BOLT, 0x6366F1),
    ("system", "系统与控制", Glyphs::SLIDERS, 0x475569),
    ("advanced", "高级", Glyphs::GEAR, 0x64748B),
    ("about", "关于", Glyphs::INFO, 0x7C3AED),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingControl {
    #[default]
    ReadOnly,
    Toggle(bool),
    Select,
    Text,
    Action,
}

#[derive(Clone, Debug, Default)]
pub struct SettingRowView {
    pub key: String,
    pub label: String,
    pub value: String,
    pub toggleable: bool,
    pub control: SettingControl,
    pub group: &'static str,
    pub description: &'static str,
}

#[derive(Clone, Debug)]
pub struct SettingsViewState {
    pub category_idx: usize,
    pub rows: Vec<SettingRowView>,
    pub row_offset: usize,
    pub modified: bool,
    pub status: String,
    pub search: String,
    pub search_focused: bool,
    pub editing: Option<(String, String)>,
    pub version_label: String,
    pub gpu_label: String,
    pub custom_build: bool,
    pub hover_pos: Option<PointF>,
}

impl Default for SettingsViewState {
    fn default() -> Self {
        Self {
            category_idx: 0,
            rows: Vec::new(),
            row_offset: 0,
            modified: false,
            status: String::new(),
            search: String::new(),
            search_focused: false,
            editing: None,
            version_label: concat!("Wisland Rust ", env!("CARGO_PKG_VERSION")).into(),
            gpu_label: String::new(),
            custom_build: true,
            hover_pos: None,
        }
    }
}

const CATEGORY_INFO: [(&str, &str); 13] = [
    (
        "位置、展开方式、主题与收起态内容。",
        "位置 屏幕 吸附 置顶 全屏 主题 配色 动效 字体 截图 录屏 毛玻璃 展开 收起 小胶囊 板块 渲染器 gpu 低内存",
    ),
    (
        "在任何窗口下都能触发的快捷键。",
        "热键 快捷键 展开 翻译 剪贴板 知识库",
    ),
    (
        "正在播放的识别方式、自动切换、歌词源与滚动歌词。",
        "媒体 播放 歌词 网易云 酷狗 优先级",
    ),
    (
        "消息模块、提醒正文、桌面弹窗与邮件未读检查。",
        "消息 邮件 deepseek dsh 弹窗 通知 imap qq 微信 飞书 钉钉",
    ),
    (
        "自选股、行情刷新间隔与涨跌幅提醒。",
        "股票 自选 行情 涨跌幅",
    ),
    (
        "天气数据源、默认城市与多城市列表。",
        "天气 城市 温度 openweather",
    ),
    (
        "翻译目标语言、模型平台与自定义接口。",
        "翻译 模型 api key 平台 接口",
    ),
    (
        "实时字幕、离线词典与 Anki 配置。",
        "实时字幕 语音 日语 词典 anki 单词本",
    ),
    ("剪贴板保留条数与主页的应用启动器。", "剪贴板 启动器 应用"),
    (
        "Obsidian 知识库、服务器连接与材料上传。",
        "知识库 obsidian ssh 服务器 上传",
    ),
    (
        "Clash Verge 与亮度控制的本地路径。",
        "系统 clash verge 代理 亮度 twinkle",
    ),
    (
        "配置文件、导入导出与恢复默认。",
        "高级 config.json 导入 导出 恢复默认",
    ),
    ("应用信息、版本与渲染设备。", "关于 版本 更新 作者 开源协议"),
];

#[derive(Clone, Debug)]
struct VisibleRow {
    index: usize,
    rect: RectF,
    heading: Option<RectF>,
}

#[derive(Clone, Debug, Default)]
pub struct SettingsHitZones {
    pub close_btn: Option<RectF>,
    pub cancel_btn: Option<RectF>,
    pub apply_btn: Option<RectF>,
    pub search: Option<RectF>,
    pub open_config: Option<RectF>,
    pub categories: Vec<(usize, RectF)>,
    pub row_actions: Vec<(String, RectF)>,
    visible: Vec<VisibleRow>,
}

impl SettingsHitZones {
    pub fn hit_close(&self, pt: PointF) -> bool {
        [self.close_btn, self.cancel_btn]
            .into_iter()
            .flatten()
            .any(|rect| contains(rect, pt))
    }
    pub fn hit_apply(&self, pt: PointF) -> bool {
        self.apply_btn.is_some_and(|r| contains(r, pt))
    }
    pub fn hit_search(&self, pt: PointF) -> bool {
        self.search.is_some_and(|r| contains(r, pt))
    }
    pub fn hit_open_config(&self, pt: PointF) -> bool {
        self.open_config.is_some_and(|r| contains(r, pt))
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
            .map(|(key, _)| key.as_str())
    }
    pub fn visible_count(&self) -> usize {
        self.visible.len()
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectF {
    RectF { x, y, w, h }
}
fn contains(r: RectF, pt: PointF) -> bool {
    pt.x >= r.x && pt.x <= r.x + r.w && pt.y >= r.y && pt.y <= r.y + r.h
}

pub fn layout_settings_hit_zones(w: RectF, state: &SettingsViewState) -> SettingsHitZones {
    let (right, bottom) = (w.x + w.w, w.y + w.h);
    let mut zones = SettingsHitZones {
        close_btn: Some(rect(right - 50.0, w.y + 16.0, 32.0, 32.0)),
        open_config: Some(rect(right - 88.0, w.y + 16.0, 32.0, 32.0)),
        apply_btn: Some(rect(right - 126.0, bottom - 48.0, 106.0, 34.0)),
        cancel_btn: Some(rect(right - 187.0, bottom - 48.0, 51.0, 34.0)),
        search: Some(rect(
            w.x + 12.0,
            w.y + HEADER + 12.0,
            SETTINGS_SIDE_W - 24.0,
            30.0,
        )),
        ..Default::default()
    };
    let query = state.search.to_lowercase();
    let nav_y = w.y + HEADER + 51.0;
    let step =
        ((bottom - FOOTER - nav_y - 18.0) / SETTINGS_CATEGORIES.len() as f32).clamp(23.0, 34.0);
    for (i, &(key, title, _, _)) in SETTINGS_CATEGORIES.iter().enumerate() {
        if query.split_whitespace().all(|word| {
            key.contains(word) || title.contains(word) || CATEGORY_INFO[i].1.contains(word)
        }) {
            zones.categories.push((
                i,
                rect(
                    w.x + 12.0,
                    nav_y + zones.categories.len() as f32 * step,
                    SETTINGS_SIDE_W - 24.0,
                    step - 4.0,
                ),
            ));
        }
    }

    let x = w.x + SETTINGS_SIDE_W + 26.0;
    let width = (right - x - 28.0).max(60.0);
    let mut y = w.y + HEADER + 66.0;
    let mut previous = None;
    for (index, row) in state.rows.iter().enumerate().skip(state.row_offset) {
        let heading = if !row.group.is_empty() && previous != Some(row.group) {
            let heading = rect(x + 7.0, y, width - 14.0, 23.0);
            y += 28.0;
            Some(heading)
        } else {
            None
        };
        if y + ROW_H > bottom - FOOTER - 12.0 {
            break;
        }
        let area = rect(x, y, width, ROW_H);
        if row.toggleable {
            zones.row_actions.push((row.key.clone(), area));
        }
        zones.visible.push(VisibleRow {
            index,
            rect: area,
            heading,
        });
        previous = Some(row.group);
        y += ROW_H;
    }
    zones
}

pub fn paint_settings_view(
    ctx: &ID2D1DeviceContext,
    f: &TextFormats,
    brands: &BrandIcons,
    w: RectF,
    palette: &Palette,
    state: &SettingsViewState,
) {
    let zones = layout_settings_hit_zones(w, state);
    let color = |light, dark| d2d_color(Rgba::rgb(if palette.dark { dark } else { light }), 1.0);
    let panel = color(0xf7f8fb, 0x191d26);
    let rail = color(0xeff2f7, 0x1f2530);
    let card = color(0xffffff, 0x252a34);
    let border = color(0xdce2ec, 0x303642);
    let field = color(0xf0f3f8, 0x343b47);
    let text = color(0x202733, 0xf3f6fc);
    let hint = color(0x586477, 0xb7c1cf);
    let on = color(0x2863ca, 0x3d7bea);
    let white = color(0xffffff, 0xffffff);
    let cur = |text: &str, r: RectF| {
        draw_txt(
            ctx,
            &f.body_sub,
            text,
            r,
            hint,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )
    };
    let btn = |text: &str, r: RectF, fg| {
        draw_txt(
            ctx,
            &f.body_medium,
            text,
            r,
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )
    };
    let glyph = |ch: char, r: RectF, fg| {
        draw_txt(
            ctx,
            &f.icon_sm,
            &ch.to_string(),
            r,
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )
    };

    fill_rr(ctx, w, 20.0, panel);
    stroke_rr(ctx, w, 20.0, border);
    let (right, bottom) = (w.x + w.w, w.y + w.h);
    let side = rect(
        w.x + 1.0,
        w.y + HEADER,
        SETTINGS_SIDE_W - 1.0,
        w.h - HEADER - FOOTER,
    );
    fill_rr(ctx, side, 0.0, rail);
    for y in [w.y + HEADER, bottom - FOOTER] {
        fill_rr(ctx, rect(w.x + 1.0, y, w.w - 2.0, 1.0), 0.0, border);
    }
    if let Some(bitmap) = brands.get("wisland") {
        let logo = d2d_rect(rect(w.x + 20.0, w.y + 15.0, 36.0, 36.0));
        unsafe {
            ctx.DrawBitmap(
                bitmap,
                Some(&logo),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
    }
    let title = rect(w.x + 68.0, w.y + 10.0, w.w - 170.0, 22.0);
    draw_txt(
        ctx,
        &f.time_bold,
        "Wisland 偏好设置",
        title,
        text,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    cur(
        "外观、交互与模块设置",
        RectF {
            y: title.y + 24.0,
            ..title
        },
    );
    let hovered = |r: RectF| state.hover_pos.is_some_and(|p| contains(r, p));
    for (area, ch) in [
        (zones.open_config, Glyphs::OPEN),
        (zones.close_btn, Glyphs::CLOSE),
    ] {
        if let Some(area) = area {
            let hov = hovered(area);
            if hov {
                fill_rr(ctx, area, 8.0, field);
            }
            glyph(ch, area, if hov { text } else { hint });
        }
    }
    if let Some(area) = zones.search {
        fill_rr(ctx, area, 10.0, field);
        stroke_rr(
            ctx,
            area,
            10.0,
            if state.search_focused { on } else { border },
        );
        glyph(
            Glyphs::SEARCH,
            rect(area.x + 7.0, area.y, 18.0, area.h),
            hint,
        );
        let value = if state.search_focused {
            format!("{}│", state.search)
        } else if state.search.is_empty() {
            "搜索分类…".into()
        } else {
            state.search.clone()
        };
        cur(&value, rect(area.x + 30.0, area.y, area.w - 36.0, area.h));
    }
    for &(i, r) in &zones.categories {
        let (_, name, ch, badge) = SETTINGS_CATEGORIES[i];
        let hov = i != state.category_idx && hovered(r);
        if i == state.category_idx {
            fill_rr(ctx, r, 9.0, field);
            fill_rr(
                ctx,
                rect(r.x + 1.0, r.y + 5.0, 3.0, (r.h - 10.0).max(5.0)),
                2.0,
                on,
            );
        } else if hov {
            fill_rr(ctx, r, 9.0, d2d_color(palette.hover, 0.85));
        }
        let area = rect(r.x + 8.0, r.y + (r.h - 20.0) / 2.0, 20.0, 20.0);
        fill_rr(ctx, area, 5.0, d2d_color(Rgba::rgb(badge), 1.0));
        glyph(ch, area, white);
        draw_txt(
            ctx,
            &f.body_medium,
            name,
            rect(r.x + 36.0, r.y, r.w - 38.0, r.h),
            text,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }
    if zones.categories.is_empty() {
        cur(
            "没有匹配的分类",
            rect(side.x + 15.0, side.y + 55.0, side.w - 25.0, 30.0),
        );
    }

    let i = state.category_idx.min(SETTINGS_CATEGORIES.len() - 1);
    let title = rect(
        w.x + SETTINGS_SIDE_W + 32.0,
        w.y + HEADER + 8.0,
        w.w - SETTINGS_SIDE_W - 52.0,
        30.0,
    );
    draw_txt(
        ctx,
        &f.time_bold,
        SETTINGS_CATEGORIES[i].1,
        title,
        text,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    cur(
        CATEGORY_INFO[i].0,
        RectF {
            y: title.y + 29.0,
            h: 20.0,
            ..title
        },
    );
    let mut groups = zones.visible.as_slice();
    while let Some(first) = groups.first() {
        let end = groups[1..]
            .iter()
            .position(|r| r.heading.is_some())
            .map_or(groups.len(), |i| i + 1);
        let (group, rest) = groups.split_at(end);
        groups = rest;
        let last = group.last().unwrap().rect;
        let background = RectF {
            h: last.y + last.h - first.rect.y,
            ..first.rect
        };
        fill_rr(ctx, background, 14.0, card);
        stroke_rr(ctx, background, 14.0, border);
        if let Some(heading) = first.heading {
            cur(state.rows[first.index].group, heading);
        }
        for (index, visible) in group.iter().enumerate() {
            let row = &state.rows[visible.index];
            let r = visible.rect;
            let right = r.x + r.w;
            let width = (r.w * 0.42).clamp(125.0, 246.0);
            let val = rect(right - width - 15.0, r.y + 15.0, width, 32.0);
            let boundary = if matches!(row.control, SettingControl::Toggle(_)) {
                right - 76.0
            } else {
                val.x
            };
            let label = rect(
                r.x + 14.0,
                r.y + if row.description.is_empty() {
                    17.0
                } else {
                    7.0
                },
                (boundary - r.x - 26.0).max(25.0),
                24.0,
            );
            draw_txt(
                ctx,
                &f.body_medium,
                &row.label,
                label,
                text,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            if !row.description.is_empty() {
                unsafe {
                    let _ = f.body_sub.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                }
                cur(
                    row.description,
                    RectF {
                        y: r.y + 28.0,
                        h: 28.0,
                        ..label
                    },
                );
                unsafe {
                    let _ = f.body_sub.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                }
            }
            match row.control {
                SettingControl::Toggle(enabled) => {
                    let track = rect(right - 57.0, r.y + 19.0, 42.0, 23.0);
                    fill_rr(ctx, track, 12.0, if enabled { on } else { field });
                    fill_rr(
                        ctx,
                        rect(
                            track.x + if enabled { 21.0 } else { 3.0 },
                            track.y + 3.0,
                            17.0,
                            17.0,
                        ),
                        9.0,
                        white,
                    );
                }
                SettingControl::ReadOnly => btn(&row.value, val, hint),
                _ => {
                    let editing = state.editing.as_ref().filter(|(key, _)| key == &row.key);
                    let hov = hovered(val);
                    fill_rr(ctx, val, 9.0, field);
                    stroke_rr(
                        ctx,
                        val,
                        9.0,
                        if editing.is_some() || hov { on } else { border },
                    );
                    let select = row.control == SettingControl::Select;
                    let visible_value = editing.map(|(_, value)| format!("{value}│"));
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        visible_value.as_deref().unwrap_or(&row.value),
                        rect(
                            val.x + 10.0,
                            val.y,
                            val.w - if select { 35.0 } else { 20.0 },
                            val.h,
                        ),
                        text,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                    if select {
                        glyph(
                            '\u{e70d}',
                            rect(val.x + val.w - 24.0, val.y, 19.0, val.h),
                            hint,
                        );
                    }
                }
            }
            if index + 1 < group.len() {
                fill_rr(
                    ctx,
                    rect(r.x + 14.0, r.y + r.h - 1.0, r.w - 28.0, 1.0),
                    0.0,
                    border,
                );
            }
        }
    }

    if state.rows.len() > zones.visible.len() && !zones.visible.is_empty() {
        let h = (w.h - HEADER - FOOTER - 20.0).max(8.0);
        let thumb = h * zones.visible.len() as f32 / state.rows.len() as f32;
        let top = w.y
            + HEADER
            + 10.0
            + (h - thumb)
                * (state.row_offset as f32
                    / state.rows.len().saturating_sub(zones.visible.len()).max(1) as f32)
                    .clamp(0.0, 1.0);
        fill_rr(
            ctx,
            rect(right - 10.0, top, 5.0, thumb.max(12.0)),
            3.0,
            field,
        );
    }
    if let Some(area) = zones.cancel_btn {
        let hov = hovered(area);
        fill_rr(ctx, area, 9.0, field);
        if hov {
            stroke_rr(ctx, area, 9.0, on);
        }
        btn("取消", area, text);
    }
    if let Some(area) = zones.apply_btn {
        let hov = hovered(area);
        fill_rr(ctx, area, 9.0, if state.modified { on } else { field });
        if hov && !state.modified {
            stroke_rr(ctx, area, 9.0, border);
        }
        btn(
            "保存并应用",
            area,
            if state.modified { white } else { hint },
        );
        let status = if !state.status.is_empty() {
            &state.status
        } else if state.modified {
            "有未保存的修改"
        } else {
            ""
        };
        if !status.is_empty() {
            fill_rr(
                ctx,
                rect(w.x + 22.0, area.y + 14.0, 7.0, 7.0),
                4.0,
                if state.modified { on } else { hint },
            );
            cur(status, rect(w.x + 36.0, area.y, w.w - 236.0, area.h));
        }
    }
}

fn d2d_rect(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}

fn stroke_rr(ctx: &ID2D1DeviceContext, r: RectF, radius: f32, color: D2D1_COLOR_F) {
    let r = rect(r.x + 0.5, r.y + 0.5, r.w - 1.0, r.h - 1.0);
    let rr = D2D1_ROUNDED_RECT {
        rect: d2d_rect(r),
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(brush) = ctx.CreateSolidColorBrush(&color, None) {
            ctx.DrawRoundedRectangle(&rr, &brush, 1.0, None);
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
