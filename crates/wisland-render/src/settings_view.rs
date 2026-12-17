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
const HEADER: f32 = 48.0;
const ROW_H: f32 = 62.0;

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
        "Obsidian 知识库目录、服务器连接、SSH 隧道与自动整理。",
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
    pub plugins: Vec<wisland_sdk::PluginMeta>,
    pub matched_categories: Option<Vec<usize>>,
}

impl Default for SettingsViewState {
    fn default() -> Self {
        Self {
            mica: false,
            modal: false,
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
            plugins: Vec::new(),
            matched_categories: None,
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
    pub close_btn: Option<RectF>,
    pub cancel_btn: Option<RectF>,
    pub apply_btn: Option<RectF>,
    pub search: Option<RectF>,
    pub open_config: Option<RectF>,
    pub categories: Vec<(usize, RectF)>,
    pub row_actions: Vec<(String, RectF)>,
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

fn row_widths(width: f32, control: SettingControl) -> (f32, f32) {
    let field = (width * 0.35).clamp(132.0, 232.0);
    let reserve = if matches!(control, SettingControl::Toggle(_)) {
        96.0
    } else {
        field + 32.0
    };
    (field, (width - reserve - 18.0).max(40.0))
}

pub fn layout_settings_hit_zones(w: RectF, state: &SettingsViewState) -> SettingsHitZones {
    let (right, bottom) = (w.x + w.w, w.y + w.h);
    let mut zones = SettingsHitZones {
        close_btn: Some(rect(right - 46.0, w.y + 8.0, 36.0, 32.0)),
        open_config: Some(rect(right - 88.0, w.y + 8.0, 36.0, 32.0)),
        apply_btn: None,
        cancel_btn: None,
        search: Some(rect(
            w.x + 14.0,
            w.y + HEADER + 10.0,
            SETTINGS_SIDE_W - 28.0,
            32.0,
        )),
        ..Default::default()
    };

    let query = state.search.trim().to_lowercase();
    let show_sections = query.is_empty();
    let mut nav_y = w.y + HEADER + 54.0;
    // Keep all sections reachable down to the 540 DIP minimum panel height.
    let step = ((w.h - 200.0) / SETTINGS_CATEGORIES.len() as f32).clamp(24.0, 38.0);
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
        if nav_y + item_h <= bottom - 12.0 {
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
        let (_, label_width) = row_widths(width, row.control);
        // Reserve two lines for longer descriptions, including at narrow widths.
        let description_width: f32 = row
            .description
            .chars()
            .map(|ch| if ch.is_ascii() { 7.0 } else { 12.0 })
            .sum();
        let height = if description_width > label_width {
            80.0
        } else {
            ROW_H
        };
        if y + height > bottom - 18.0 {
            break;
        }
        let area = rect(x, y, width, height);
        if row.toggleable {
            zones.row_actions.push((row.key.clone(), area));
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

    let tint = |light, night, alpha| D2D1_COLOR_F {
        a: alpha,
        ..color(light, night)
    };
    let window_bg = tint(0xEFF3F8, 0x202329, if state.mica { 0.34 } else { 1.0 });
    let card_bg = tint(0xFFFFFF, 0xFFFFFF, if dark { 0.060 } else { 0.66 });
    let card_hover = tint(0x2A485D, 0xFFFFFF, 0.035);
    let border = tint(0x132942, 0xFFFFFF, 0.085);
    let divider = tint(0x132942, 0xFFFFFF, 0.09);
    let control_bg = tint(0xFFFFFF, 0xFFFFFF, if dark { 0.065 } else { 0.73 });
    let control_hover = tint(0xEDF2F7, 0xFFFFFF, if dark { 0.11 } else { 0.88 });
    let control_border = tint(0x102338, 0xFFFFFF, 0.115);
    let nav_active = tint(0xFFFFFF, 0xFFFFFF, if dark { 0.115 } else { 0.62 });
    let nav_hover = tint(0xFFFFFF, 0xFFFFFF, if dark { 0.06 } else { 0.36 });
    let text = color(0x1B1E22, 0xF8F9FB);
    let hint = color(0x535A63, 0xC6CAD2);
    let section_fg = color(0x535D68, 0xB5BEC8);
    let accent = color(0x0067C0, 0x60CDFF);
    let accent_hover = color(0x1874C4, 0x57BCEB);
    let knob_on = color(0xFFFFFF, 0x131E24);
    let knob_off = color(0x535A63, 0xCED3DB);
    let toggle_border_off = color(0x777F89, 0xADB6C0);
    let close_red = d2d_color(Rgba::rgb(0xC42B1C), 1.0);
    let white = d2d_color(Rgba::rgb(0xFFFFFF), 1.0);
    let ok_green = color(0x107C10, 0x6CCB5F);
    let err_red = color(0xC42B1C, 0xFF99A4);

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

    // One continuous backdrop under the title bar, navigation and cards.
    // Layered windows cannot display DWM Mica, so keep an opaque base there.
    let radius = if state.mica { 0.0 } else { 10.0 };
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
            w.x,
            w.y,
            tint(0x95C7FF, 0x548DCE, if dark { 0.24 } else { 0.38 }),
        ),
        (
            right,
            w.y + w.h,
            tint(0x90DDD7, 0x468B91, if dark { 0.20 } else { 0.29 }),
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
                crate::d2d::make_radial_gradient(f, ctx, &stops, D2D_POINT_2F { x, y }, w.w * 0.76)
            {
                ctx.FillRoundedRectangle(&shell, &brush);
            }
        }
    }
    if !state.mica {
        stroke_rr(ctx, w, radius, border, 1.0);
    }

    let field = |area: RectF, focused: bool, hover: bool, editable: bool| {
        let bg = if focused {
            color(0xFFFFFF, 0x202226)
        } else if hover {
            control_hover
        } else {
            control_bg
        };
        fill_rr(ctx, area, 4.0, bg);
        stroke_rr(ctx, area, 4.0, control_border, 1.0);
        let thickness = if focused { 2.0 } else { 1.0 };
        let line = if focused {
            accent
        } else if editable {
            tint(0x15293D, 0xFFFFFF, 0.38)
        } else {
            control_border
        };
        fill_rr(
            ctx,
            rect(
                area.x + 2.0,
                area.y + area.h - thickness,
                area.w - 4.0,
                thickness,
            ),
            thickness / 2.0,
            line,
        );
    };

    // Compact Fluent title bar (48px)
    if let Some(bitmap) = brands.get("wisland") {
        let logo = d2d_rect(rect(w.x + 16.0, w.y + 13.0, 22.0, 22.0));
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
        rect(w.x + 46.0, w.y + 12.0, 180.0, 24.0),
        text,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Subtle auto-save / error status pill in title bar
    if !state.status.is_empty() {
        let is_err = state.status.contains("须")
            || state.status.contains("失败")
            || state.status.contains("错误")
            || state.status.contains("冲突")
            || state.status.contains("无效")
            || state.status.contains("不可用");
        let dot_col = if is_err { err_red } else { ok_green };
        let pill_w = ((state.status.chars().count() as f32) * 12.0 + 36.0).clamp(96.0, 320.0);
        let pill = rect(right - 98.0 - pill_w, w.y + 11.0, pill_w, 26.0);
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

    // Title bar utility buttons (Open config + Win11 red-hover Close)
    if let Some(area) = zones.open_config {
        let hov = hovered(area);
        if hov {
            fill_rr(ctx, area, 6.0, nav_hover);
        }
        glyph(Glyphs::OPEN, area, if hov { text } else { hint });
    }
    if let Some(area) = zones.close_btn {
        let hov = hovered(area);
        if hov {
            fill_rr(ctx, area, 6.0, close_red);
        }
        glyph(Glyphs::CLOSE, area, if hov { white } else { hint });
    }

    // Sidebar Fluent search box
    if let Some(area) = zones.search {
        field(area, state.search_focused, hovered(area), true);
        glyph(
            Glyphs::SEARCH,
            rect(area.x + 8.0, area.y, 18.0, area.h),
            if state.search_focused { accent } else { hint },
        );
        let value = if state.search_focused {
            format!("{}│", state.search)
        } else if state.search.is_empty() {
            "查找设置".into()
        } else {
            state.search.clone()
        };
        sub_txt(
            &value,
            rect(area.x + 30.0, area.y, area.w - 38.0, area.h),
            if state.search.is_empty() && !state.search_focused {
                hint
            } else {
                text
            },
        );
    }

    // Sidebar section headers
    for &(label, r) in &zones.section_headers {
        sub_txt(label, r, section_fg);
    }

    // Sidebar NavigationView items (clean monochrome icon + left vertical accent pill)
    for &(i, r) in &zones.categories {
        let (_, name, ch, _) = SETTINGS_CATEGORIES[i];
        let active = i == state.category_idx;
        let hov = !active && hovered(r);
        if active {
            fill_rr(ctx, r, 6.0, nav_active);
            fill_rr(
                ctx,
                rect(r.x + 1.0, r.y + (r.h - 16.0) * 0.5, 3.0, 16.0),
                1.5,
                accent,
            );
        } else if hov {
            fill_rr(ctx, r, 6.0, nav_hover);
        }
        let icon_r = rect(r.x + 11.0, r.y, 20.0, r.h);
        glyph(ch, icon_r, if active { accent } else { hint });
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
            format!("共找到 {} 项设置，可直接点击下方结果修改。", state.rows.len())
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

    // Grouped Fluent SettingsCards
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
                text,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
        fill_rr(ctx, card_rect, 8.0, card_bg);

        for (idx, visible) in group.iter().enumerate() {
            let row = &state.rows[visible.index];
            let r = visible.rect;
            let row_hov = row.toggleable && hovered(r);

            // Full-row subtle Fluent hover feedback
            if row_hov {
                let inset = rect(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0);
                let radius = if group.len() == 1 || idx == 0 || idx + 1 == group.len() {
                    7.0
                } else {
                    2.0
                };
                fill_rr(ctx, inset, radius, card_hover);
            }

            let row_right = r.x + r.w;
            let (ctrl_w, label_w) = row_widths(r.w, row.control);
            let val_rect = rect(
                row_right - ctrl_w - 18.0,
                r.y + (r.h - 32.0) * 0.5,
                ctrl_w,
                32.0,
            );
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
                        h: r.h - 40.0,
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
                    let state_txt = if enabled { "开" } else { "关" };
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        state_txt,
                        rect(row_right - 90.0, r.y, 24.0, r.h),
                        if enabled { text } else { hint },
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    );
                    let track = rect(row_right - 58.0, r.y + (r.h - 20.0) * 0.5, 40.0, 20.0);
                    let knob_d = if row_hov { 13.0 } else { 12.0 };
                    let knob_y = track.y + (track.h - knob_d) * 0.5;
                    if enabled {
                        fill_rr(
                            ctx,
                            track,
                            10.0,
                            if row_hov { accent_hover } else { accent },
                        );
                        let knob_x = track.x + track.w - knob_d - 4.0;
                        fill_rr(
                            ctx,
                            rect(knob_x, knob_y, knob_d, knob_d),
                            knob_d * 0.5,
                            knob_on,
                        );
                    } else {
                        if row_hov {
                            fill_rr(ctx, track, 10.0, control_bg);
                        }
                        stroke_rr(ctx, track, 10.0, toggle_border_off, 1.4);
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
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        &row.value,
                        val_rect,
                        hint,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    );
                }
                _ => {
                    let editing = state.editing.as_ref().filter(|(key, _)| key == &row.key);
                    let ctrl_hov = hovered(val_rect) || row_hov;
                    field(
                        val_rect,
                        editing.is_some(),
                        ctrl_hov,
                        row.control == SettingControl::Text,
                    );
                    let is_select = row.control == SettingControl::Select;
                    let is_action =
                        matches!(row.control, SettingControl::Action | SettingControl::Dialog);
                    let has_chevron = is_select || is_action;
                    let mut text_left = val_rect.x + 11.0;
                    if row.key == "island.font_color"
                        && let Some(color) = Rgba::from_hex(&row.value)
                    {
                        let sample = rect(text_left, val_rect.y + 8.0, 16.0, 16.0);
                        fill_rr(ctx, sample, 8.0, d2d_color(color, 1.0));
                        stroke_rr(ctx, sample, 8.0, control_border, 1.0);
                        text_left += 24.0;
                    }
                    let visible_value = editing.map(|(_, value)| format!("{value}│"));
                    draw_txt(
                        ctx,
                        &f.body_sub,
                        visible_value.as_deref().unwrap_or(&row.value),
                        rect(
                            text_left,
                            val_rect.y,
                            val_rect.x + val_rect.w
                                - text_left
                                - if has_chevron { 23.0 } else { 11.0 },
                            val_rect.h,
                        ),
                        text,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                    if has_chevron {
                        let ch = if is_select { '\u{e70d}' } else { '\u{e76c}' };
                        glyph(
                            ch,
                            rect(val_rect.x + val_rect.w - 24.0, val_rect.y, 18.0, val_rect.h),
                            hint,
                        );
                    }
                }
            }

            if idx + 1 < group.len() {
                fill_rr(
                    ctx,
                    rect(r.x + 16.0, r.y + r.h - 1.0, r.w - 32.0, 1.0),
                    0.0,
                    divider,
                );
            }
        }

        // Crisp 1px Fluent card outline drawn on top of row highlights
        stroke_rr(ctx, card_rect, 8.0, border, 1.0);
    }

    // Thin Fluent overlay scrollbar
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
            tint(0x172A40, 0xFFFFFF, 0.36),
        );
    }
    if state.modal {
        fill_rr(
            ctx,
            w,
            radius,
            tint(0x101A28, 0x060910, if dark { 0.36 } else { 0.21 }),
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
