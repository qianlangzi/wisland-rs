use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_ROUNDED_RECT,
    ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    IDWriteTextFormat,
};
use wisland_core::shape::{PointF, RectF};
use wisland_core::theme::{Glyphs, Palette, Rgba};

use crate::brand::BrandIcons;
use crate::compact::{TextFormats, d2d_color};

pub const SETTINGS_W: f32 = 980.0;
pub const SETTINGS_H: f32 = 690.0;
pub const SETTINGS_SIDE_W: f32 = 240.0;
const HEADER: f32 = 50.0;
const ROW_H: f32 = 60.0;

pub const SETTINGS_CATEGORIES: &[(&str, &str, char, u32)] = &[
    ("look", "外观与个性化", Glyphs::EYE, 0x60CDFF),
    ("hotkeys", "全局快捷键", Glyphs::BOLT, 0xF59E0B),
    ("media", "媒体与歌词", Glyphs::MUSIC, 0xEC4899),
    ("notify", "消息与提醒", Glyphs::MESSAGE, 0x10B981),
    ("stocks", "自选股与行情", Glyphs::STOCK, 0xEF4444),
    ("weather", "天气", Glyphs::CLOUD, 0x0EA5E9),
    ("translate", "翻译", Glyphs::TRANSLATE, 0x38BDF8),
    ("launcher", "剪贴板与启动器", Glyphs::CLIP, 0xF97316),
    ("knowledge", "知识收集", Glyphs::BOLT, 0x6366F1),
    ("plugins", "插件管理", Glyphs::BOLT, 0xA855F7),
    ("system", "系统与控制", Glyphs::SLIDERS, 0x94A3B8),
    ("advanced", "配置文件与重置", Glyphs::GEAR, 0x94A3B8),
    ("about", "关于 Wisland", Glyphs::INFO, 0x60CDFF),
];

const CATEGORY_SECTIONS: &[(usize, &str)] = &[(0, "常规"), (3, "功能模块"), (10, "系统")];

const CATEGORY_INFO: [(&str, &str); 13] = [
    (
        "位置、展开交互、主题配色、显卡渲染与收起态视图。",
        "位置 屏幕 吸附 置顶 全屏 主题 配色 动效 字体 字体颜色 文字 色值 截图 录屏 毛玻璃 展开 收起 小胶囊 板块 渲染器 gpu 显卡 低内存",
    ),
    (
        "在任意窗口下都可直接触发的全局快捷键。",
        "热键 快捷键 展开 剪贴板 知识库",
    ),
    (
        "播放识别优先级、自动切入媒体视图与滚动歌词源。",
        "媒体 播放 歌词 网易云 酷狗 优先级",
    ),
    (
        "启用的消息来源、正文预览、桌面弹窗与快速跳转应用路径。",
        "消息 邮件 deepseek dsh 弹窗 通知 qq 微信 飞书 钉钉",
    ),
    (
        "自选股列表、行情刷新间隔、涨跌幅与到价提醒。",
        "股票 自选 行情 涨跌幅 研报",
    ),
    (
        "天气数据源、默认城市、多城市列表与收起态绑定城市。",
        "天气 城市 温度 openweather",
    ),
    (
        "免费免 Key 多引擎翻译（Google / Bing / MyMemory）、目标语言与智能互译。",
        "翻译 translate google bing mymemory 语种 词典 音标 互译",
    ),
    ("剪贴板保留条数与主页快捷应用启动器。", "剪贴板 启动器 应用"),
    (
        "选择保存位置和归档方式。默认仅在本机收集。",
        "知识库 obsidian ssh 服务器 上传",
    ),
    (
        "管理已注册的 Wisland 功能插件、控制标签页显示与查看开发指南。",
        "插件 plugin 扩展 打卡 sdk 二创 开关",
    ),
    (
        "Clash Verge 代理控制配置目录与程序路径。",
        "系统 clash verge 代理 检查更新",
    ),
    (
        "打开、导入导出配置文件或一键恢复出厂默认。",
        "高级 config.json 导入 导出 恢复默认",
    ),
    (
        "应用版本、构建方式与当前激活的图形渲染设备。",
        "关于 版本 显卡 渲染设备 开源协议",
    ),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingControl {
    #[default]
    ReadOnly,
    Toggle(bool),
    Select,
    Text,
    Action,
    Dialog,
}

#[derive(Clone, Debug, Default)]
pub struct SettingRowView {
    pub key: String,
    pub label: String,
    pub value: String,
    pub toggleable: bool,
    pub control: SettingControl,
    pub group: String,
    pub description: String,
}

#[derive(Clone, Debug)]
pub struct SettingsViewState {
    pub mica: bool,
    pub modal: bool,
    pub knowledge_advanced: bool,
    pub category_idx: usize,
    pub rows: Vec<SettingRowView>,
    pub row_offset: usize,
    pub category_offset: usize,
    pub modified: bool,
    pub status: String,
    pub search: String,
    pub search_focused: bool,
    pub editing: Option<(String, String)>,
    pub ime_preedit: String,
    pub select_all: bool,
    pub version_label: String,
    pub gpu_label: String,
    pub custom_build: bool,
    pub hover_pos: Option<PointF>,
    pub plugins: Vec<wisland_sdk::PluginMeta>,
    pub matched_categories: Option<Vec<usize>>,
    pub update_action_label: Option<String>,
}

impl Default for SettingsViewState {
    fn default() -> Self {
        Self {
            mica: false,
            modal: false,
            knowledge_advanced: false,
            category_idx: 0,
            rows: Vec::new(),
            row_offset: 0,
            category_offset: 0,
            modified: false,
            status: String::new(),
            search: String::new(),
            search_focused: false,
            editing: None,
            ime_preedit: String::new(),
            select_all: false,
            version_label: concat!("Wisland Rust ", env!("CARGO_PKG_VERSION")).into(),
            gpu_label: String::new(),
            custom_build: true,
            hover_pos: None,
            plugins: Vec::new(),
            matched_categories: None,
            update_action_label: None,
        }
    }
}

#[derive(Clone, Debug)]
struct VisibleRow {
    index: usize,
    rect: RectF,
    heading: Option<RectF>,
}

#[derive(Clone, Debug, Default)]
pub struct SettingsHitZones {
    pub max_category_offset: usize,
    pub close_btn: Option<RectF>,
    pub cancel_btn: Option<RectF>,
    pub apply_btn: Option<RectF>,
    pub search: Option<RectF>,
    pub open_config: Option<RectF>,
    pub categories: Vec<(usize, RectF)>,
    pub row_actions: Vec<(String, RectF)>,
    pub row_controls: Vec<(String, RectF)>,
    section_headers: Vec<(&'static str, RectF)>,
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
    pub fn control_rect(&self, key: &str) -> Option<RectF> {
        self.row_controls
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, r)| *r)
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

fn estimate_text_w(s: &str) -> f32 {
    s.chars()
        .map(|ch| if ch.is_ascii() { 7.4 } else { 13.0 })
        .sum()
}

fn control_width(row_w: f32, row: &SettingRowView) -> f32 {
    match row.control {
        SettingControl::Toggle(_) => 44.0,
        SettingControl::Text => (row_w * 0.34).clamp(156.0, 236.0),
        SettingControl::Action => (estimate_text_w(&row.value) + 32.0).clamp(64.0, 196.0),
        SettingControl::Select => {
            let swatch = if row.key == "island.font_color" && Rgba::from_hex(&row.value).is_some() {
                22.0
            } else {
                0.0
            };
            (estimate_text_w(&row.value) + swatch + 42.0).clamp(84.0, 224.0)
        }
        SettingControl::Dialog => (estimate_text_w(&row.value) + 28.0).clamp(72.0, 210.0),
        SettingControl::ReadOnly => (row_w * 0.36).clamp(120.0, 240.0),
    }
}

fn row_widths(width: f32, row: &SettingRowView) -> (f32, f32) {
    let ctrl_w = control_width(width, row);
    let reserve = ctrl_w + 38.0;
    (ctrl_w, (width - reserve - 18.0).max(40.0))
}

pub fn layout_settings_hit_zones(w: RectF, state: &SettingsViewState) -> SettingsHitZones {
    let (right, bottom) = (w.x + w.w, w.y + w.h);
    let mut zones = SettingsHitZones {
        close_btn: Some(rect(right - 44.0, w.y + 10.0, 30.0, 30.0)),
        open_config: Some(rect(right - 82.0, w.y + 10.0, 30.0, 30.0)),
        apply_btn: None,
        cancel_btn: None,
        search: Some(rect(
            w.x + 14.0,
            w.y + HEADER + 8.0,
            SETTINGS_SIDE_W - 28.0,
            34.0,
        )),
        ..Default::default()
    };

    let query = state.search.trim().to_lowercase();
    let mut nav_y = w.y + HEADER + 54.0;
    let count = SETTINGS_CATEGORIES.len();
    let available = (bottom - nav_y - 12.0).max(0.0);
    let headers = CATEGORY_SECTIONS.len() as f32 * 32.0 - 10.0;
    let show_sections = query.is_empty() && available >= headers + count as f32 * 24.0;
    let space = available - if show_sections { headers } else { 0.0 };
    let step = (space / count as f32).clamp(24.0, 38.0);
    let visible = ((space + 2.0) / 24.0).floor() as usize;
    let matches_count = state.matched_categories.as_ref().map_or(count, Vec::len);
    zones.max_category_offset = matches_count.saturating_sub(visible);
    let mut skip = state.category_offset.min(zones.max_category_offset);
    let item_h = step - 2.0;
    for (i, &(key, title, _, _)) in SETTINGS_CATEGORIES.iter().enumerate() {
        let matches = if let Some(matched) = &state.matched_categories {
            matched.contains(&i)
        } else {
            query.split_whitespace().all(|word| {
                key.contains(word) || title.contains(word) || CATEGORY_INFO[i].1.contains(word)
            })
        };
        if !matches {
            continue;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        if show_sections
            && let Some(&(_, section_title)) =
                CATEGORY_SECTIONS.iter().find(|&&(start, _)| start == i)
        {
            if i > 0 {
                nav_y += 10.0;
            }
            zones.section_headers.push((
                section_title,
                rect(w.x + 22.0, nav_y, SETTINGS_SIDE_W - 36.0, 20.0),
            ));
            nav_y += 22.0;
        }
        if nav_y + item_h <= bottom - 12.0 + 0.01 {
            zones
                .categories
                .push((i, rect(w.x + 12.0, nav_y, SETTINGS_SIDE_W - 24.0, item_h)));
        }
        nav_y += step;
    }

    let x = w.x + SETTINGS_SIDE_W + 30.0;
    let width = (right - x - 30.0).max(60.0);
    let mut y = w.y + HEADER + 82.0;
    let mut previous = None;
    for (index, row) in state.rows.iter().enumerate().skip(state.row_offset) {
        let heading = if !row.group.is_empty() && previous != Some(row.group.as_str()) {
            if previous.is_some() {
                y += 12.0;
            }
            let heading = rect(x + 2.0, y, width - 4.0, 22.0);
            y += 28.0;
            Some(heading)
        } else {
            None
        };
        let (ctrl_w, label_width) = row_widths(width, row);
        // Reserve two lines for longer descriptions, including at narrow widths.
        let description_width: f32 = row
            .description
            .chars()
            .map(|ch| if ch.is_ascii() { 7.0 } else { 12.0 })
            .sum();
        let height = if description_width > label_width {
            78.0
        } else {
            ROW_H
        };
        if y + height > bottom - 18.0 {
            break;
        }
        let area = rect(x, y, width, height);
        let ctrl_h = match row.control {
            SettingControl::Toggle(_) => 24.0,
            SettingControl::Text => 32.0,
            _ => 30.0,
        };
        let ctrl_rect = rect(
            x + width - ctrl_w - 18.0,
            y + (height - ctrl_h) * 0.5,
            ctrl_w,
            ctrl_h,
        );
        if row.toggleable {
            zones.row_actions.push((row.key.clone(), area));
            zones.row_controls.push((row.key.clone(), ctrl_rect));
        }
        zones.visible.push(VisibleRow {
            index,
            rect: area,
            heading,
        });
        previous = Some(row.group.as_str());
        y += height;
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
    let dark = palette.dark;
    let color = |light, dark_hex| d2d_color(Rgba::rgb(if dark { dark_hex } else { light }), 1.0);
    let rgba = |hex, alpha| D2D1_COLOR_F {
        a: alpha,
        ..d2d_color(Rgba::rgb(hex), 1.0)
    };
    let tint = |light, night, alpha| D2D1_COLOR_F {
        a: alpha,
        ..color(light, night)
    };

    // Dynamic Island liquid-glass palette
    let window_bg = tint(0xF3F6FB, 0x11141B, if state.mica { 0.72 } else { 1.0 });
    let sidebar_bg = tint(0xE9EEF6, 0x0B0E14, if dark { 0.48 } else { 0.55 });
    let card_bg = tint(0xFFFFFF, 0xFFFFFF, if dark { 0.045 } else { 0.76 });
    let card_hover = tint(0x0F172A, 0xFFFFFF, if dark { 0.042 } else { 0.032 });
    let border = tint(0x0F172A, 0xFFFFFF, if dark { 0.085 } else { 0.08 });
    let divider = tint(0x0F172A, 0xFFFFFF, if dark { 0.065 } else { 0.07 });
    let input_bg = tint(0xFFFFFF, 0x07090E, if dark { 0.58 } else { 0.88 });
    let input_hover = tint(0xFFFFFF, 0x0B0E16, if dark { 0.72 } else { 0.96 });
    let input_focus_bg = tint(0xFFFFFF, 0x0D111A, if dark { 0.92 } else { 1.0 });
    let control_bg = tint(0x0F172A, 0xFFFFFF, if dark { 0.075 } else { 0.055 });
    let control_hover = tint(0x0F172A, 0xFFFFFF, if dark { 0.135 } else { 0.10 });
    let control_border = tint(0x0F172A, 0xFFFFFF, if dark { 0.12 } else { 0.11 });
    let nav_active = tint(0xFFFFFF, 0xFFFFFF, if dark { 0.10 } else { 0.86 });
    let nav_hover = tint(0xFFFFFF, 0xFFFFFF, if dark { 0.05 } else { 0.48 });
    let text = color(0x111827, 0xF3F5F9);
    let hint = color(0x64748B, 0x9CA3B4);
    let section_fg = color(0x64748B, 0x7E8799);
    let accent = color(0x0078D4, 0x38BDF8);
    let accent_hover = color(0x106EBE, 0x56CCF8);
    let accent_soft = tint(0x0078D4, 0x38BDF8, if dark { 0.16 } else { 0.11 });
    let accent_soft_hover = tint(0x0078D4, 0x38BDF8, if dark { 0.25 } else { 0.18 });
    let accent_border = tint(0x0078D4, 0x38BDF8, if dark { 0.42 } else { 0.35 });
    let selection_bg = tint(0x0078D4, 0x38BDF8, if dark { 0.30 } else { 0.22 });
    let knob_on = color(0xFFFFFF, 0xFFFFFF);
    let knob_off = color(0xFFFFFF, 0xCBD5E1);
    let toggle_track_off = tint(0x0F172A, 0xFFFFFF, if dark { 0.12 } else { 0.15 });
    let close_red = d2d_color(Rgba::rgb(0xE11D48), 1.0);
    let danger_soft = tint(0xE11D48, 0xF87171, if dark { 0.18 } else { 0.12 });
    let danger_border = tint(0xE11D48, 0xF87171, if dark { 0.45 } else { 0.35 });
    let danger_fg = color(0xBE123C, 0xFCA5A5);
    let white = d2d_color(Rgba::rgb(0xFFFFFF), 1.0);
    let ok_green = color(0x10B981, 0x34D399);
    let err_red = color(0xE11D48, 0xFB7185);

    let sub_txt =
        |s: &str, r: RectF, fg| draw_txt(ctx, &f.body_sub, s, r, fg, DWRITE_TEXT_ALIGNMENT_LEADING);
    let glyph = |ch: char, r: RectF, fg| {
        draw_txt(
            ctx,
            &f.icon_md,
            &ch.to_string(),
            r,
            fg,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )
    };
    let hovered = |r: RectF| state.hover_pos.is_some_and(|p| contains(r, p));

    // Continuous liquid-glass backdrop with soft ambient aurora
    let radius = if state.mica { 0.0 } else { 14.0 };
    fill_rr(ctx, w, radius, window_bg);
    let right = w.x + w.w;
    let side = rect(w.x, w.y + HEADER, SETTINGS_SIDE_W, w.h - HEADER);
    let shell = D2D1_ROUNDED_RECT {
        rect: d2d_rect(w),
        radiusX: radius,
        radiusY: radius,
    };
    for (x, y, hue) in [
        (
            w.x + 80.0,
            w.y + 40.0,
            tint(0x7DD3FC, 0x38BDF8, if dark { 0.12 } else { 0.24 }),
        ),
        (
            right - 60.0,
            w.y + w.h - 40.0,
            tint(0xA5B4FC, 0x6366F1, if dark { 0.10 } else { 0.18 }),
        ),
    ] {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: hue,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F { a: 0.0, ..hue },
            },
        ];
        unsafe {
            if let Some(brush) =
                crate::d2d::make_radial_gradient(f, ctx, &stops, D2D_POINT_2F { x, y }, w.w * 0.68)
            {
                ctx.FillRoundedRectangle(&shell, &brush);
            }
        }
    }

    // Subtle frosted sidebar column + hairline divider
    fill_rr(
        ctx,
        rect(w.x, w.y, SETTINGS_SIDE_W, w.h),
        radius,
        sidebar_bg,
    );
    fill_rr(
        ctx,
        rect(w.x + SETTINGS_SIDE_W - 1.0, w.y, 1.0, w.h),
        0.0,
        divider,
    );

    if !state.mica {
        stroke_rr(ctx, w, radius, border, 1.0);
    }

    // Helper: draw an editable input field with selection highlight, inline IME preedit & caret
    let draw_input_field = |area: RectF,
                            pill_radius: f32,
                            focused: bool,
                            hover: bool,
                            value: &str,
                            placeholder: &str,
                            left_pad: f32,
                            select_all: bool,
                            preedit: &str| {
        let bg = if focused {
            input_focus_bg
        } else if hover {
            input_hover
        } else {
            input_bg
        };
        fill_rr(ctx, area, pill_radius, bg);
        if focused {
            stroke_rr(ctx, area, pill_radius, accent, 1.5);
        } else {
            stroke_rr(
                ctx,
                area,
                pill_radius,
                if hover {
                    tint(0x0F172A, 0xFFFFFF, if dark { 0.22 } else { 0.18 })
                } else {
                    control_border
                },
                1.0,
            );
        }

        let text_x = area.x + left_pad;
        let max_w = (area.x + area.w - text_x - 10.0).max(20.0);
        let text_r = rect(text_x, area.y, max_w, area.h);

        if focused {
            let show_sel = select_all && !value.is_empty() && preedit.is_empty();
            if show_sel {
                let sel_w = estimate_text_w(value).min(max_w - 4.0).max(8.0);
                fill_rr(
                    ctx,
                    rect(text_x - 2.0, area.y + 6.0, sel_w + 4.0, area.h - 12.0),
                    4.0,
                    selection_bg,
                );
            }
            if preedit.is_empty() {
                if !value.is_empty() {
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        value,
                        text_r,
                        text,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                }
                let caret_x = (text_x + estimate_text_w(value) + 1.0).min(area.x + area.w - 8.0);
                fill_rr(
                    ctx,
                    rect(caret_x, area.y + 7.0, 1.8, area.h - 14.0),
                    0.9,
                    accent,
                );
            } else {
                let combined = format!("{value}{preedit}");
                draw_txt(
                    ctx,
                    &f.body_sub,
                    &combined,
                    text_r,
                    text,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                let base_w = estimate_text_w(value);
                let pre_w = estimate_text_w(preedit).max(8.0);
                let pre_x = (text_x + base_w).min(area.x + area.w - 14.0);
                let avail_pre = (area.x + area.w - 10.0 - pre_x).max(4.0);
                let draw_pre_w = pre_w.min(avail_pre);
                fill_rr(
                    ctx,
                    rect(pre_x, area.y + area.h - 6.0, draw_pre_w, 1.8),
                    0.9,
                    accent,
                );
                let caret_x = (pre_x + draw_pre_w + 1.0).min(area.x + area.w - 8.0);
                fill_rr(
                    ctx,
                    rect(caret_x, area.y + 7.0, 1.8, area.h - 14.0),
                    0.9,
                    accent,
                );
            }
        } else if value.is_empty() || value == "未设置" {
            let label = if value.is_empty() { placeholder } else { value };
            draw_txt(
                ctx,
                &f.body_sub,
                label,
                text_r,
                hint,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        } else {
            draw_txt(
                ctx,
                &f.body_sub,
                value,
                text_r,
                text,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
    };

    // Minimalist title bar (50px)
    if let Some(bitmap) = brands.get("wisland") {
        let logo = d2d_rect(rect(w.x + 16.0, w.y + 14.0, 22.0, 22.0));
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
    draw_txt(
        ctx,
        &f.body_medium,
        "Wisland 设置",
        rect(w.x + 46.0, w.y + 13.0, 180.0, 24.0),
        text,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Floating glass auto-save / status capsule in title bar
    if !state.status.is_empty() {
        let is_err = state.status.contains("须")
            || state.status.contains("失败")
            || state.status.contains("错误")
            || state.status.contains("冲突")
            || state.status.contains("无效")
            || state.status.contains("不可用");
        let dot_col = if is_err { err_red } else { ok_green };
        let pill_w = (estimate_text_w(&state.status) + 38.0).clamp(96.0, 320.0);
        let pill = rect(right - 96.0 - pill_w, w.y + 12.0, pill_w, 26.0);
        fill_rr(ctx, pill, 13.0, control_bg);
        stroke_rr(ctx, pill, 13.0, border, 1.0);
        fill_rr(
            ctx,
            rect(pill.x + 11.0, pill.y + 9.5, 7.0, 7.0),
            3.5,
            dot_col,
        );
        sub_txt(
            &state.status,
            rect(pill.x + 24.0, pill.y + 1.0, pill.w - 32.0, pill.h - 2.0),
            if is_err { err_red } else { hint },
        );
    }

    // Title bar pill utility buttons (Open config + Close)
    if let Some(area) = zones.open_config {
        let hov = hovered(area);
        if hov {
            fill_rr(ctx, area, 10.0, control_hover);
        }
        glyph(Glyphs::OPEN, area, if hov { text } else { hint });
    }
    if let Some(area) = zones.close_btn {
        let hov = hovered(area);
        if hov {
            fill_rr(ctx, area, 10.0, close_red);
        }
        glyph(Glyphs::CLOSE, area, if hov { white } else { hint });
    }

    // Sidebar pill search box
    if let Some(area) = zones.search {
        let preedit = if state.search_focused {
            state.ime_preedit.as_str()
        } else {
            ""
        };
        draw_input_field(
            area,
            17.0,
            state.search_focused,
            hovered(area),
            &state.search,
            "查找设置",
            32.0,
            state.search_focused && state.select_all,
            preedit,
        );
        glyph(
            Glyphs::SEARCH,
            rect(area.x + 10.0, area.y, 18.0, area.h),
            if state.search_focused { accent } else { hint },
        );
    }

    // Sidebar section headers
    for &(label, r) in &zones.section_headers {
        sub_txt(label, r, section_fg);
    }

    // Sidebar capsule navigation items with per-category accent tint
    for &(i, r) in &zones.categories {
        let (_, name, ch, cat_hex) = SETTINGS_CATEGORIES[i];
        let cat_color = rgba(cat_hex, 1.0);
        let active = i == state.category_idx;
        let hov = !active && hovered(r);
        if active {
            fill_rr(ctx, r, 10.0, nav_active);
            stroke_rr(ctx, r, 10.0, border, 1.0);
            fill_rr(
                ctx,
                rect(r.x + 3.0, r.y + (r.h - 14.0) * 0.5, 3.0, 14.0),
                1.5,
                cat_color,
            );
        } else if hov {
            fill_rr(ctx, r, 10.0, nav_hover);
        }
        let icon_r = rect(r.x + 12.0, r.y, 20.0, r.h);
        glyph(
            ch,
            icon_r,
            if active {
                cat_color
            } else if hov {
                rgba(cat_hex, 0.85)
            } else {
                hint
            },
        );
        draw_txt(
            ctx,
            &f.body_medium,
            name,
            rect(r.x + 38.0, r.y, r.w - 44.0, r.h),
            if active || hov { text } else { hint },
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }
    if zones.categories.is_empty() {
        sub_txt(
            "没有匹配的分类",
            rect(side.x + 18.0, side.y + 62.0, side.w - 30.0, 26.0),
            hint,
        );
    }

    // Main content page header
    let cat_idx = state.category_idx.min(SETTINGS_CATEGORIES.len() - 1);
    let page_title = rect(
        w.x + SETTINGS_SIDE_W + 30.0,
        w.y + HEADER + 14.0,
        w.w - SETTINGS_SIDE_W - 60.0,
        28.0,
    );
    let trimmed_search = state.search.trim();
    let (title_text, sub_text): (String, String) = if !trimmed_search.is_empty() {
        let sub = if state.rows.is_empty() {
            "未找到匹配的设置项，试试换个关键词（支持设置名、说明、选项值、插件名）。".into()
        } else {
            format!(
                "共找到 {} 项设置，可直接点击下方结果修改。",
                state.rows.len()
            )
        };
        (format!("搜索结果 · {trimmed_search}"), sub)
    } else {
        (
            SETTINGS_CATEGORIES[cat_idx].1.to_owned(),
            CATEGORY_INFO[cat_idx].0.to_owned(),
        )
    };
    draw_txt(
        ctx,
        &f.settings_title,
        &title_text,
        page_title,
        text,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    sub_txt(
        &sub_text,
        RectF {
            y: page_title.y + 33.0,
            h: 20.0,
            ..page_title
        },
        hint,
    );

    // Grouped Liquid-Glass Settings Cards
    let mut groups = zones.visible.as_slice();
    while let Some(first) = groups.first() {
        let end = groups[1..]
            .iter()
            .position(|r| r.heading.is_some())
            .map_or(groups.len(), |i| i + 1);
        let (group, rest) = groups.split_at(end);
        groups = rest;
        let last = group.last().unwrap().rect;
        let card_rect = RectF {
            h: last.y + last.h - first.rect.y,
            ..first.rect
        };
        if let Some(heading) = first.heading {
            draw_txt(
                ctx,
                &f.nav_bold,
                &state.rows[first.index].group,
                heading,
                section_fg,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
        fill_rr(ctx, card_rect, 14.0, card_bg);

        for (idx, visible) in group.iter().enumerate() {
            let row = &state.rows[visible.index];
            let r = visible.rect;
            let row_hov = row.toggleable && hovered(r);

            // Subtle row hover lift (only for whole-row interactive types)
            if row_hov && row.control != SettingControl::Text {
                let inset = rect(r.x + 2.0, r.y + 2.0, r.w - 4.0, r.h - 4.0);
                let r_rad = if group.len() == 1 || idx == 0 || idx + 1 == group.len() {
                    12.0
                } else {
                    6.0
                };
                fill_rr(ctx, inset, r_rad, card_hover);
            }

            let row_right = r.x + r.w;
            let (ctrl_w, label_w) = row_widths(r.w, row);
            let label_r = rect(
                r.x + 18.0,
                r.y + if row.description.is_empty() {
                    (r.h - 22.0) / 2.0
                } else {
                    9.0
                },
                label_w,
                22.0,
            );
            draw_txt(
                ctx,
                &f.body_medium,
                &row.label,
                label_r,
                text,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            if !row.description.is_empty() {
                unsafe {
                    let _ = f.body_sub.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                }
                sub_txt(
                    &row.description,
                    RectF {
                        y: r.y + 31.0,
                        h: r.h - 38.0,
                        ..label_r
                    },
                    hint,
                );
                unsafe {
                    let _ = f.body_sub.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                }
            }

            match row.control {
                SettingControl::Toggle(enabled) => {
                    let track = rect(
                        row_right - 18.0 - 44.0,
                        r.y + (r.h - 24.0) * 0.5,
                        44.0,
                        24.0,
                    );
                    let knob_d = if enabled { 18.0 } else { 16.0 };
                    let knob_y = track.y + (track.h - knob_d) * 0.5;
                    if enabled {
                        fill_rr(
                            ctx,
                            track,
                            12.0,
                            if row_hov { accent_hover } else { accent },
                        );
                        let knob_x = track.x + track.w - knob_d - 3.0;
                        fill_rr(
                            ctx,
                            rect(knob_x, knob_y, knob_d, knob_d),
                            knob_d * 0.5,
                            knob_on,
                        );
                    } else {
                        fill_rr(
                            ctx,
                            track,
                            12.0,
                            if row_hov {
                                control_hover
                            } else {
                                toggle_track_off
                            },
                        );
                        stroke_rr(ctx, track, 12.0, control_border, 1.0);
                        let knob_x = track.x + 4.0;
                        fill_rr(
                            ctx,
                            rect(knob_x, knob_y, knob_d, knob_d),
                            knob_d * 0.5,
                            knob_off,
                        );
                    }
                }
                SettingControl::ReadOnly => {
                    let val_rect = rect(row_right - ctrl_w - 18.0, r.y, ctrl_w, r.h);
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        &row.value,
                        val_rect,
                        hint,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    );
                }
                SettingControl::Action => {
                    // Compact auto-sized capsule button (no stretched bar, no chevron)
                    let btn = rect(
                        row_right - ctrl_w - 18.0,
                        r.y + (r.h - 30.0) * 0.5,
                        ctrl_w,
                        30.0,
                    );
                    let btn_hov = hovered(btn) || row_hov;
                    let is_primary = matches!(
                        row.key.as_str(),
                        "!install_plugin"
                            | "!check_update"
                            | "!knowledge_health"
                            | "!bilibili_bridge_setup"
                    );
                    let is_danger = matches!(row.key.as_str(), "!reset" | "!uninstall_plugin");
                    let (bg, brd, fg) = if is_danger && btn_hov {
                        (danger_soft, danger_border, danger_fg)
                    } else if is_primary {
                        (
                            if btn_hov {
                                accent_soft_hover
                            } else {
                                accent_soft
                            },
                            accent_border,
                            if dark { accent_hover } else { accent },
                        )
                    } else {
                        (
                            if btn_hov { control_hover } else { control_bg },
                            if btn_hov {
                                tint(0x0F172A, 0xFFFFFF, if dark { 0.22 } else { 0.16 })
                            } else {
                                control_border
                            },
                            text,
                        )
                    };
                    fill_rr(ctx, btn, 15.0, bg);
                    stroke_rr(ctx, btn, 15.0, brd, 1.0);
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        &row.value,
                        rect(btn.x + 8.0, btn.y, btn.w - 16.0, btn.h),
                        fg,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                    );
                }
                SettingControl::Dialog => {
                    // Clean navigation row: right-aligned value text + subtle chevron (no boxy bar)
                    let chev_r = rect(row_right - 34.0, r.y, 18.0, r.h);
                    let val_r = rect(row_right - ctrl_w - 18.0, r.y, ctrl_w - 22.0, r.h);
                    let is_configured = row.value == "已配置";
                    if is_configured {
                        let dot_x =
                            (val_r.x + val_r.w - estimate_text_w(&row.value) - 12.0).max(val_r.x);
                        fill_rr(
                            ctx,
                            rect(dot_x, r.y + (r.h - 6.0) * 0.5, 6.0, 6.0),
                            3.0,
                            ok_green,
                        );
                    }
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        &row.value,
                        val_r,
                        if row_hov || is_configured { text } else { hint },
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    );
                    glyph('\u{e76c}', chev_r, if row_hov { accent } else { hint });
                }
                SettingControl::Select => {
                    // Compact auto-sized pill selector with subtle downward chevron
                    let pill = rect(
                        row_right - ctrl_w - 18.0,
                        r.y + (r.h - 30.0) * 0.5,
                        ctrl_w,
                        30.0,
                    );
                    let pill_hov = hovered(pill) || row_hov;
                    fill_rr(
                        ctx,
                        pill,
                        10.0,
                        if pill_hov { control_hover } else { control_bg },
                    );
                    stroke_rr(
                        ctx,
                        pill,
                        10.0,
                        if pill_hov {
                            tint(0x0F172A, 0xFFFFFF, if dark { 0.22 } else { 0.16 })
                        } else {
                            control_border
                        },
                        1.0,
                    );
                    let mut text_left = pill.x + 12.0;
                    if row.key == "island.font_color"
                        && let Some(c) = Rgba::from_hex(&row.value)
                    {
                        let sample = rect(text_left, pill.y + 7.0, 16.0, 16.0);
                        fill_rr(ctx, sample, 8.0, d2d_color(c, 1.0));
                        stroke_rr(ctx, sample, 8.0, control_border, 1.0);
                        text_left += 22.0;
                    }
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        &row.value,
                        rect(
                            text_left,
                            pill.y,
                            (pill.x + pill.w - text_left - 24.0).max(16.0),
                            pill.h,
                        ),
                        text,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                    glyph(
                        '\u{e70d}',
                        rect(pill.x + pill.w - 24.0, pill.y, 18.0, pill.h),
                        if pill_hov { text } else { hint },
                    );
                }
                SettingControl::Text => {
                    // Recessed pill-rounded input well with live focus ring, selection & IME preedit
                    let val_rect = rect(
                        row_right - ctrl_w - 18.0,
                        r.y + (r.h - 32.0) * 0.5,
                        ctrl_w,
                        32.0,
                    );
                    let editing = state.editing.as_ref().filter(|(key, _)| key == &row.key);
                    let focused = editing.is_some();
                    let val_str = editing.map(|(_, v)| v.as_str()).unwrap_or(&row.value);
                    let preedit = if focused {
                        state.ime_preedit.as_str()
                    } else {
                        ""
                    };
                    draw_input_field(
                        val_rect,
                        10.0,
                        focused,
                        hovered(val_rect) || row_hov,
                        val_str,
                        "未设置",
                        12.0,
                        focused && state.select_all,
                        preedit,
                    );
                }
            }

            if idx + 1 < group.len() {
                fill_rr(
                    ctx,
                    rect(r.x + 18.0, r.y + r.h - 1.0, r.w - 36.0, 1.0),
                    0.0,
                    divider,
                );
            }
        }

        // Crisp 1px glass rim drawn on top of row highlights
        stroke_rr(ctx, card_rect, 14.0, border, 1.0);
    }

    // Thin floating pill scrollbar
    if state.rows.len() > zones.visible.len() && !zones.visible.is_empty() {
        let track_h = (w.h - HEADER - 28.0).max(20.0);
        let thumb_h = (track_h * zones.visible.len() as f32 / state.rows.len() as f32).max(28.0);
        let max_off = state.rows.len().saturating_sub(zones.visible.len()).max(1) as f32;
        let thumb_y = w.y
            + HEADER
            + 14.0
            + (track_h - thumb_h) * (state.row_offset as f32 / max_off).clamp(0.0, 1.0);
        fill_rr(
            ctx,
            rect(right - 9.0, thumb_y, 4.0, thumb_h),
            2.0,
            tint(0x0F172A, 0xFFFFFF, if dark { 0.28 } else { 0.22 }),
        );
    }
    if state.modal {
        fill_rr(
            ctx,
            w,
            radius,
            tint(0x0F172A, 0x05070C, if dark { 0.42 } else { 0.22 }),
        );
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

fn stroke_rr(
    ctx: &ID2D1DeviceContext,
    r: RectF,
    radius: f32,
    color: D2D1_COLOR_F,
    stroke_width: f32,
) {
    let inset = stroke_width * 0.5;
    let r = rect(
        r.x + inset,
        r.y + inset,
        r.w - stroke_width,
        r.h - stroke_width,
    );
    let rr = D2D1_ROUNDED_RECT {
        rect: d2d_rect(r),
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Some(brush) = crate::d2d::solid_brush(ctx, &color) {
            ctx.DrawRoundedRectangle(&rr, &brush, stroke_width, None);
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
        if let Some(b) = crate::d2d::solid_brush(ctx, &color) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_sidebar_reaches_every_category() {
        for h in [690., 540., 520., 485.5, 453.5, 350.] {
            let mut state = SettingsViewState::default();
            let bounds = rect(0., 0., 910., h);
            let first = layout_settings_hit_zones(bounds, &state);
            if h >= 453.5 {
                assert_eq!(first.categories.len(), SETTINGS_CATEGORIES.len());
            }
            state.category_offset = first.max_category_offset;
            let last = layout_settings_hit_zones(bounds, &state);
            assert_eq!(
                last.categories.last().unwrap().0,
                SETTINGS_CATEGORIES.len() - 1
            );
        }
    }

    #[test]
    fn narrow_panel_keeps_all_categories_and_wrapped_row_targets() {
        let state = SettingsViewState {
            rows: vec![
                SettingRowView {
                    description: "留空时由本机计算行情和分时指标。填写 TradingAgents HTTP 基址可获取多智能体研报。".into(),
                    key: "url".into(),
                    toggleable: true,
                    control: SettingControl::Text,
                    ..Default::default()
                },
                SettingRowView {
                    key: "token".into(),
                    toggleable: true,
                    control: SettingControl::Dialog,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let zones = layout_settings_hit_zones(rect(0., 0., 780., 540.), &state);
        assert_eq!(zones.categories.len(), SETTINGS_CATEGORIES.len());
        let url = zones.visible[0].rect;
        let token = zones.visible[1].rect;
        assert!(url.h > token.h);
        assert_eq!(url.y + url.h, token.y);
        assert_eq!(zones.hit_row_action(token.center()), Some("token"));
    }
}
