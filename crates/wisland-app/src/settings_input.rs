use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use wisland_core::config::Config;
use wisland_render::{
    SETTINGS_CATEGORIES, SettingRowView, SettingsViewState, settings_view::SettingControl,
};
use wisland_services::translate::{LANGUAGES, language_label};
use wisland_win32::{
    HotkeyManager, IslandWindow, TrayMenuItem, launch_app, parse_hotkey, pick_open_file,
    pick_open_files, prompt_list, prompt_secret, prompt_text,
};

use crate::knowledge_config::{self, KnowledgeMode};
use crate::typography;

use crate::{HOTKEY_CLIPBOARD_ID, HOTKEY_KNOWLEDGE_ID, HOTKEY_TOGGLE_ID, HOTKEY_TRANSLATE_ID};

const HOTKEYS: &[(&str, &str, i32)] = &[
    ("hotkeys.toggle", "展开 / 收起", HOTKEY_TOGGLE_ID),
    ("hotkeys.translate", "快速翻译剪贴板", HOTKEY_TRANSLATE_ID),
    ("hotkeys.clipboard", "打开剪贴板", HOTKEY_CLIPBOARD_ID),
    (
        "hotkeys.knowledge_capture",
        "收集到知识库",
        HOTKEY_KNOWLEDGE_ID,
    ),
];
pub const MESSAGE_MODULES: &[(&str, &str)] = &[
    ("qq", "QQ"),
    ("wechat", "微信"),
    ("mail", "邮件"),
    ("feishu", "飞书"),
    ("dingtalk", "钉钉"),
    ("dsh", "DeepSeek"),
];

#[derive(Clone, Copy)]
enum Input {
    Bool,
    Text,
    Secret,
    Integer(u64, u64),
    Decimal(f64, f64),
    Choice(&'static [(&'static str, &'static str)]),
    List,
    Toggles(&'static [(&'static str, &'static str)]),
    Json(bool),
    Action,
}
use Input::*;
type Field = (&'static str, &'static str, Input);
const LOOK: &[Field] = &[
    (
        "island.edge",
        "吸附位置",
        Choice(&[
            ("top", "顶部"),
            ("bottom", "底部"),
            ("left", "左侧"),
            ("right", "右侧"),
        ]),
    ),
    ("island.pos", "沿边位置（0–1）", Decimal(0.0, 1.0)),
    ("island.screen_name", "显示器", Action),
    ("island.keep_on_top", "保持置顶", Bool),
    ("island.hug_fullscreen", "全屏时贴物理边缘", Bool),
    ("island.avoid_other_islands", "避让其他悬浮窗", Bool),
    (
        "island.theme",
        "主题",
        Choice(&[
            ("auto", "跟随背景自动"),
            ("light", "浅色毛玻璃"),
            ("dark", "深色毛玻璃"),
            ("rouge", "胭脂撞色"),
            ("sky", "晴空渐变"),
        ]),
    ),
    ("island.font_family", "字体", Action),
    ("island.font_color", "字体颜色", Action),
    (
        "island.motion",
        "动效风格",
        Choice(&[
            ("full", "灵动（全部动效）"),
            ("standard", "标准（基础弹性）"),
            ("quiet", "简约（省电低耗）"),
        ]),
    ),
    (
        "island.renderer",
        "渲染后端（重启生效）",
        Choice(&[
            ("auto", "自动（优先 GPU）"),
            ("gpu", "GPU 硬件加速"),
            ("warp", "低内存（WARP）"),
            ("software", "兼容软件渲染"),
        ]),
    ),
    (
        "island.gpu_preference",
        "显卡策略（重启生效）",
        Choice(&[
            ("auto", "自动（跟随桌面主显，推荐）"),
            ("low_power", "强制核显（仅混合输出）"),
            ("high_performance", "独显高性能"),
        ]),
    ),
    ("island.exclude_from_capture", "防截屏", Bool),
    ("island.blur_fps", "背景刷新率（帧/秒）", Integer(2, 30)),
    ("audio.click_enabled", "主界面点击音效", Bool),
    ("audio.click_volume", "点击音量（%）", Integer(0, 100)),
    ("audio.plugin_volume", "插件音量（%）", Integer(0, 100)),
    (
        "island.expand_mode",
        "展开方式",
        Choice(&[
            ("hover", "悬停展开"),
            ("always", "常驻展开"),
            ("never", "长关"),
        ]),
    ),
    ("island.hover_expand", "悬停默认展开", Bool),
    (
        "island.hover_expand_ms",
        "悬停延迟（毫秒）",
        Integer(0, 1000),
    ),
    (
        "island.collapse_delay_ms",
        "收起延迟（毫秒）",
        Integer(0, 2000),
    ),
    ("island.passthrough", "鼠标穿透", Bool),
    ("island.hide_fullscreen", "前台全屏时隐藏", Bool),
    ("island.compact_on_maximize", "最大化时收起", Bool),
    (
        "island.compact_view",
        "关闭轮换时的默认内容",
        Choice(&[
            ("clock", "时间天气"),
            ("pet", "小形象"),
            ("music", "正在播放"),
            ("monitor", "系统监控"),
        ]),
    ),
    (
        "island.compact_cycle_items",
        "参与轮播的内容",
        Toggles(&[
            ("pet", "小形象"),
            ("clock", "时间天气"),
            ("monitor", "系统监控"),
            ("music", "正在播放"),
        ]),
    ),
    (
        "island.compact_cycle_durations",
        "各内容停留时间（秒）",
        Action,
    ),
    ("island.pet_pack", "小形象表情包", Action),
    (
        "island.pet_fit",
        "表情图片适配方式",
        Choice(&[
            ("stretch", "拉伸铺满（可爱宽屏）"),
            ("cover", "等比裁切铺满"),
            ("contain", "完整居中"),
        ]),
    ),
    ("island.pet_cycle_s", "表情轮播间隔（秒）", Integer(0, 600)),
    ("!pet_pack_manage", "制作 / 管理自定义表情包", Action),
    ("island.tab_order", "板块顺序（每行一个 ID）", List),
    (
        "island.hidden_tabs",
        "隐藏板块",
        Toggles(&[
            ("stock", "股票"),
            ("weather", "天气"),
            ("trans", "翻译"),
            ("ctl", "控制"),
            ("clip", "剪贴板"),
            ("knowledge", "知识"),
        ]),
    ),
];
const MEDIA: &[Field] = &[
    ("media.auto_show", "开始播放时自动显示", Bool),
    ("media.lyrics", "显示滚动歌词", Bool),
    ("media.online_details", "在线补全封面和时长", Bool),
    ("media.bilibili_bridge", "B 站字幕 / 歌词桥接", Bool),
    (
        "media.bilibili_subtitle_mode",
        "B 站字幕语言",
        Choice(&[
            ("zh", "优先中文（默认，简洁）"),
            ("original", "优先外语原词"),
            ("bilingual", "双语同显（自动滚动）"),
        ]),
    ),
    ("!bilibili_bridge_setup", "安装 B 站字幕脚本", Action),
    ("media.lyrics_sources", "歌词回退顺序", Text),
    ("media.lyrics_custom_url", "自定义歌词 API", Text),
    ("media.priority", "播放器识别顺序", List),
];
const NOTIFY: &[Field] = &[
    ("notify.modules", "启用的消息模块", Toggles(MESSAGE_MODULES)),
    (
        "notify.body_preview",
        "正文预览",
        Toggles(&[
            ("qq", "QQ"),
            ("wechat", "微信"),
            ("mail", "邮件"),
            ("feishu", "飞书"),
            ("dingtalk", "钉钉"),
        ]),
    ),
    ("notify.popup.enabled", "桌面消息弹窗", Bool),
    (
        "notify.popup.position",
        "弹窗位置",
        Choice(&[
            ("center_bottom", "中心底部"),
            ("center_top", "中心顶部"),
            ("bottom_left", "左下角"),
            ("bottom_right", "右下角"),
            ("top_left", "左上角"),
            ("top_right", "右上角"),
        ]),
    ),
    ("notify.popup.size", "弹窗大小（%）", Integer(70, 160)),
    ("dsh.enabled", "DeepSeek 桌面提醒", Bool),
    ("dsh.body_chars", "正文长度", Integer(40, 240)),
    ("dsh.sessions_dir", "会话目录", Text),
    ("notify.open.qq", "QQ 路径", Text),
    ("notify.open.wechat", "微信路径", Text),
    ("notify.open.mail", "邮件应用路径", Text),
    ("notify.open.feishu", "飞书路径", Text),
    ("notify.open.dingtalk", "钉钉路径", Text),
    ("notify.open.dsh", "DeepSeek 路径", Text),
];
const STOCKS: &[Field] = &[
    ("stocks.watchlist", "自选股", List),
    ("stocks.interval", "刷新间隔（秒）", Integer(2, 60)),
    ("stocks.pct_alert", "涨跌幅提醒（%）", Decimal(0.0, 20.0)),
    ("stocks.alerts", "到价提醒", Json(false)),
    ("stocks.research.api_url", "研究 API 地址", Text),
    ("stocks.research.api_token", "研究 API 令牌", Secret),
];
const WEATHER: &[Field] = &[
    ("weather.api_key", "OpenWeather API Key", Secret),
    (
        "weather.units",
        "温度单位",
        Choice(&[("metric", "摄氏度 °C"), ("imperial", "华氏度 °F")]),
    ),
    ("weather.interval_min", "刷新间隔（分钟）", Integer(5, 180)),
    ("weather.city", "默认城市", Text),
    ("weather.cities", "城市列表", Action),
    ("weather.pinned_city", "收起态绑定城市", Action),
];
const LAUNCHER: &[Field] = &[
    ("clipboard.max", "剪贴板保留条数", Integer(1, 100)),
    ("launcher", "启动器条目", Action),
];
const KNOWLEDGE_MODES: &[(&str, &str)] = &[
    ("local_only", "仅本地收集（无需 AI）"),
    ("direct", "直连 AI 模型"),
    ("server", "远程服务器（HTTPS 直连）"),
    ("ssh", "远程服务器（SSH 隧道）"),
];
const KNOWLEDGE_LAYOUTS: &[(&str, &str)] = &[
    ("simple", "使用独立目录"),
    ("existing", "沿用我的分类"),
    ("inbox", "统一放入收件箱"),
    ("para", "经典 PARA"),
    ("flat", "平铺到根目录"),
];
const KNOWLEDGE_PROFILES: &[(&str, &str)] = &[
    ("general", "通用（不限定专业领域）"),
    ("para", "经典 PARA 分类"),
    ("dev", "软件开发与工程"),
    ("academic", "学术科研与论文"),
    ("business", "商业分析与金融"),
    ("custom", "自定义（按下方分类与说明）"),
];
const MINERU_MODES: &[(&str, &str)] = &[
    ("off", "关闭（使用内置文本解析）"),
    ("cloud", "MinerU 官方云端 API v4"),
    ("self_hosted", "自建 MinerU HTTP 服务"),
];

fn knowledge_fields(config: &Config) -> Vec<Field> {
    let mode = knowledge_config::mode(config);
    let mineru_mode = config
        .get_str("knowledge.mineru_mode")
        .unwrap_or("off")
        .trim()
        .to_ascii_lowercase();
    let mut rows: Vec<Field> = vec![
        ("knowledge.vault", "保存位置", Action),
        ("knowledge.layout", "归档方式", Action),
    ];
    let existing = config.get_str("knowledge.layout") == Some("existing");
    if existing {
        rows.push(("knowledge.folders", "允许分类的目录", Action));
    }
    rows.push(("knowledge.mode", "整理方式", Choice(KNOWLEDGE_MODES)));
    match mode {
        KnowledgeMode::Local => {
            rows.push(("knowledge.local_archive", "自动生成本地 Markdown", Bool));
        }
        KnowledgeMode::Direct => {
            rows.push(("!knowledge_llm_preset", "模型服务", Action));
            rows.push(("knowledge.llm_model", "模型名称", Text));
            rows.push(("knowledge.llm_key", "API Key", Secret));
            rows.push(("!knowledge_health", "测试模型连接", Action));
        }
        KnowledgeMode::Server => {
            rows.push(("knowledge.server_url", "知识 API 地址", Text));
            rows.push(("knowledge.token", "访问令牌", Secret));
            rows.push(("!knowledge_health", "检查服务器连接", Action));
        }
        KnowledgeMode::Ssh => {
            rows.push(("knowledge.ssh_host", "SSH 主机", Text));
            rows.push(("knowledge.ssh_user", "SSH 用户", Text));
            rows.push(("knowledge.ssh_port", "SSH 端口", Integer(1, 65535)));
            rows.push((
                "knowledge.ssh_remote_port",
                "远端 API 端口",
                Integer(1, 65535),
            ));
            rows.push((
                "knowledge.ssh_local_port",
                "本地转发端口",
                Integer(1, 65535),
            ));
            rows.push(("knowledge.ssh_key", "SSH 私钥文件", Action));
            rows.push(("knowledge.token", "访问令牌", Secret));
            rows.push(("!knowledge_health", "检查服务器连接", Action));
        }
    }
    rows.push(("!knowledge_preview", "保存预览", Action));
    rows.push(("!knowledge_advanced", "高级设置", Action));
    if mode == KnowledgeMode::Local {
        rows.push(("!knowledge_health", "检查输出目录状态", Action));
    }
    if matches!(
        config.get_str("knowledge.layout"),
        Some("existing" | "inbox" | "simple" | "para")
    ) {
        rows.push(("knowledge.inbox", "收件箱位置", Action));
    }
    if config.get_str("knowledge.layout") == Some("para") {
        rows.push(("knowledge.resources", "资源根目录", Action));
    }
    if config.get_str("knowledge.layout") != Some("inbox") {
        rows.push(("knowledge.interview_questions", "面试题目目录", Action));
        rows.push(("knowledge.interview_materials", "面试复习资料目录", Action));
    }
    rows.push(("knowledge.attachments", "附件目录", Action));
    rows.push(("knowledge.template", "笔记模板", Action));
    rows.push(("knowledge.organizer_enabled", "自动关联与总索引", Bool));
    if config.get_bool("knowledge.organizer_enabled") != Some(false) {
        rows.push(("knowledge.index", "索引目录", Action));
    }
    if existing {
        rows.push(("knowledge.link_history", "关联已有笔记", Bool));
        rows.push(("knowledge.remember", "记住手动分类", Bool));
        rows.push(("!knowledge_forget", "清除本库分类记忆", Action));
    }
    if mode == KnowledgeMode::Direct {
        rows.push(("knowledge.llm_base", "模型 API 地址", Text));
        rows.push(("knowledge.speech_model", "语音转写模型（可选）", Text));
        rows.push((
            "knowledge.mineru_mode",
            "文档解析（MinerU）",
            Choice(MINERU_MODES),
        ));
        if mineru_mode == "cloud" {
            rows.push(("knowledge.mineru_token", "MinerU Token", Secret));
        } else if mineru_mode == "self_hosted" {
            rows.push(("knowledge.mineru_api_url", "MinerU 服务地址", Text));
            rows.push(("knowledge.mineru_token", "MinerU Token（可选）", Secret));
        }
    }
    if mode != KnowledgeMode::Local {
        rows.push(("knowledge.profile", "领域预设", Choice(KNOWLEDGE_PROFILES)));
        if !existing && config.get_str("knowledge.layout") != Some("inbox") {
            rows.push(("knowledge.categories", "自定义分类目录", List));
        }
        rows.push(("knowledge.custom_prompt", "整理偏好说明", Text));
        rows.push(("knowledge.interview_mode", "面试拆题模式", Bool));
        rows.push(("knowledge.auto_upload", "自动提交新材料", Bool));
        rows.push((
            "knowledge.upload_delay_s",
            "上传延迟（秒）",
            Integer(0, 600),
        ));
    }
    rows.push((
        "knowledge.max_upload_mb",
        "采集上限（MiB）",
        Integer(1, 2048),
    ));
    rows
}
const TRANSLATE: &[Field] = &[
    (
        "translate.engine",
        "默认翻译引擎",
        Choice(&[
            ("auto", "自动（Google 优先 · Bing 直连兜底）"),
            ("google", "Google Translate（130+ 语种 + 词典）"),
            ("bing", "Bing 微软翻译（国内直连 · 156 语种）"),
            ("mymemory", "MyMemory（官方免费兜底）"),
        ]),
    ),
    ("translate.source_language", "默认源语言", Action),
    ("translate.target_language", "默认目标语言", Action),
    ("translate.smart_flip", "中外智能互译", Bool),
];
const SYSTEM: &[Field] = &[
    ("system.autostart", "开机自动启动", Bool),
    ("system.hardware_capsules", "硬件状态胶囊提醒", Bool),
    ("updates.github_repo", "更新源（GitHub owner/repo）", Text),
    ("updates.mirror_url", "更新镜像地址", Text),
    ("!check_update", "检查更新", Action),
    ("clash.config_dir", "Clash Verge 配置目录", Text),
    ("clash.app", "Clash Verge 程序", Text),
];
const ADVANCED: &[Field] = &[
    ("!open", "打开配置文件", Action),
    ("!folder", "显示配置所在文件夹", Action),
    ("!diagnostics", "导出脱敏诊断日志", Action),
    ("!replay_onboarding", "重新查看新手引导", Action),
    ("!reload", "重新读取配置", Action),
    ("!import", "导入配置", Action),
    ("!export", "导出配置", Action),
    ("!reset", "恢复出厂默认", Action),
];

pub struct Draft {
    baseline: Config,
    pub config: Config,
    replace: bool,
}

impl Draft {
    pub fn new(config: &Config) -> Self {
        Self {
            baseline: config.clone(),
            config: config.clone(),
            replace: false,
        }
    }

    pub fn candidate(&self, live: &Config) -> Config {
        if self.replace {
            self.config.clone()
        } else {
            live.with_edits(&self.baseline, &self.config)
        }
    }

    pub(crate) fn modified(&self) -> bool {
        self.replace || self.config != self.baseline
    }
}

fn fields(category: &str, config: &Config) -> Vec<Field> {
    match category {
        "look" => LOOK.to_vec(),
        "hotkeys" => HOTKEYS
            .iter()
            .map(|&(key, label, _)| (key, label, Text))
            .collect(),
        "media" => MEDIA.to_vec(),
        "notify" => NOTIFY.to_vec(),
        "stocks" => STOCKS.to_vec(),
        "weather" => WEATHER.to_vec(),
        "translate" => TRANSLATE.to_vec(),
        "launcher" => LAUNCHER.to_vec(),
        "knowledge" => knowledge_fields(config),
        "system" => SYSTEM.to_vec(),
        "advanced" => ADVANCED.to_vec(),
        _ => Vec::new(),
    }
}

fn row(key: &str, label: &str, value: String, interactive: bool) -> SettingRowView {
    SettingRowView {
        key: key.into(),
        label: label.into(),
        value,
        toggleable: interactive,
        ..Default::default()
    }
}

fn category(index: usize) -> &'static str {
    SETTINGS_CATEGORIES
        .get(index)
        .map_or("look", |entry| entry.0)
}

fn find_field(key: &str, view: &SettingsViewState, cfg: &Config) -> Option<Field> {
    if let Some(found) = fields(category(view.category_idx), cfg)
        .into_iter()
        .find(|(field, _, _)| *field == key)
    {
        return Some(found);
    }
    for &(cat_key, _, _, _) in SETTINGS_CATEGORIES {
        if let Some(found) = fields(cat_key, cfg)
            .into_iter()
            .find(|(field, _, _)| *field == key)
        {
            return Some(found);
        }
    }
    None
}

pub fn inline_text(key: &str, view: &SettingsViewState, draft: &Draft) -> Option<String> {
    let (_, _, input) = find_field(key, view, &draft.config)?;
    if !matches!(input, Text | Integer(..) | Decimal(..)) {
        return None;
    }
    let value = draft.config.get(key);
    Some(if value.is_some_and(Value::is_number) {
        value.unwrap().to_string()
    } else {
        value.and_then(Value::as_str).unwrap_or_default().into()
    })
}

pub fn save_inline(
    key: &str,
    value: &str,
    view: &SettingsViewState,
    draft: &mut Draft,
) -> Result<(), String> {
    let (_, _, input) = find_field(key, view, &draft.config).ok_or("设置项已不可用")?;
    let value = value.trim();
    let entry = match input {
        Integer(min, max) => value
            .parse::<u64>()
            .ok()
            .filter(|value| (min..=max).contains(value))
            .map(|value| json!(value))
            .ok_or_else(|| format!("请输入 {min}–{max} 的整数"))?,
        Decimal(min, max) => value
            .parse::<f64>()
            .ok()
            .filter(|value| (min..=max).contains(value))
            .map(|value| json!(value))
            .ok_or_else(|| format!("请输入 {min}–{max} 的数值"))?,
        Text => json!(value),
        _ => return Err("此设置项使用选择器".into()),
    };
    if draft.config.get(key) != Some(&entry) {
        knowledge_config::set_field(&mut draft.config, key, entry);
        if key == "weather.city" {
            draft.config.set("weather.lat", Value::Null);
            draft.config.set("weather.lon", Value::Null);
        }
    }
    Ok(())
}

fn build_category_rows(
    selected: &str,
    cfg: &Config,
    view: &SettingsViewState,
) -> Vec<(SettingRowView, String)> {
    if selected == "about" {
        return vec![
            (
                row("", "版本", view.version_label.clone(), false),
                String::new(),
            ),
            (
                row("", "当前渲染器", view.gpu_label.clone(), false),
                String::new(),
            ),
            (
                row(
                    "",
                    "定制版更新保护",
                    if view.custom_build {
                        "已启用"
                    } else {
                        "未启用"
                    }
                    .into(),
                    false,
                ),
                String::new(),
            ),
        ];
    }
    if selected == "plugins" {
        let hidden = crate::config_sync::extract_string_list(cfg, "island.hidden_tabs");
        let mut out = Vec::new();

        let mut install_row = row(
            "!install_plugin",
            "安装外部插件",
            "选择 manifest.json".into(),
            true,
        );
        install_row.group = "外部插件管理".into();
        install_row.description =
            "选择插件目录中的 manifest.json，验证后立即热加载到导航栏，无需重启。".into();
        install_row.control = SettingControl::Action;
        out.push((
            install_row,
            "install 安装 导入 外部插件 rhai manifest".into(),
        ));

        let ext_count = view.plugins.iter().filter(|m| m.external).count();
        let mut uninstall_row = row(
            "!uninstall_plugin",
            "卸载外部插件",
            format!("{ext_count} 个可卸载"),
            true,
        );
        uninstall_row.group = "外部插件管理".into();
        uninstall_row.description = "彻底删除已安装的外部插件目录并立即从导航栏移除。".into();
        uninstall_row.control = SettingControl::Action;
        out.push((uninstall_row, "uninstall remove 删除 卸载 外部插件".into()));

        let mut reload_row = row("!reload_plugins", "重新加载外部插件", "热重载".into(), true);
        reload_row.group = "外部插件管理".into();
        reload_row.description =
            "重新扫描并加载 plugins/ 下的脚本插件，修改代码后无需重启即可生效。".into();
        reload_row.control = SettingControl::Action;
        out.push((reload_row, "reload 刷新 热重载 脚本".into()));

        let mut open_dir = row(
            "!open_plugins_dir",
            "打开 plugins 目录",
            "打开".into(),
            true,
        );
        open_dir.group = "外部插件管理".into();
        open_dir.description = "在资源管理器中查看外部插件存放目录。".into();
        open_dir.control = SettingControl::Action;
        out.push((open_dir, "folder 目录 文件夹 plugins".into()));

        if view.plugins.is_empty() {
            let mut empty = row("", "暂未注册插件", "0 个".into(), false);
            empty.group = "已安装插件".into();
            empty.description = "点击上方「安装外部插件」添加新功能。".into();
            out.push((empty, "plugin 插件 扩展".into()));
        } else {
            for meta in &view.plugins {
                let enabled = !hidden.iter().any(|h| h == meta.id);
                let kind_tag = if meta.external {
                    "外部插件"
                } else {
                    "内置插件"
                };
                let mut item = row(
                    &format!("!plugin_toggle:{}", meta.id),
                    &format!("{}  ({})", meta.name, meta.id),
                    if enabled { "已启用" } else { "已隐藏" }.into(),
                    true,
                );
                item.group = "已安装插件".into();
                item.description = format!(
                    "[{kind_tag}] v{} · {} — {}",
                    meta.version, meta.author, meta.description
                );
                item.control = SettingControl::Toggle(enabled);
                let extra = format!(
                    "{} {} {} {} {}",
                    meta.id, meta.name, meta.author, meta.description, kind_tag
                );
                out.push((item, extra));
            }
        }
        let mut guide = row(
            "!open_plugin_guide",
            "打开插件开发指南",
            "打开".into(),
            true,
        );
        guide.group = "开发者工具".into();
        guide.description =
            "查看 docs/PLUGIN_DEV.md，了解如何编写热插拔 Rhai 插件或源码插件。".into();
        guide.control = SettingControl::Action;
        out.push((guide, "sdk plugin 二创 文档 开发指南 rhai".into()));
        return out;
    }
    let mut group = "";
    let mut visible = fields(selected, cfg);
    if selected == "knowledge"
        && !view.knowledge_advanced
        && view.search.trim().is_empty()
        && let Some(i) = visible
            .iter()
            .position(|(key, _, _)| *key == "!knowledge_advanced")
    {
        visible.truncate(i + 1);
    }
    let mut out: Vec<(SettingRowView, String)> = visible
        .into_iter()
        .map(|(key, label, input)| {
            if let Some(title) = section_heading(key) {
                group = title;
            }
            let value = if key == "!knowledge_advanced" {
                if view.knowledge_advanced {
                    "收起".into()
                } else {
                    "展开".into()
                }
            } else if key == "!check_update"
                && let Some(label) = &view.update_action_label
            {
                label.clone()
            } else {
                value_text(cfg, key, input)
            };
            let mut item = row(key, label, value, true);
            item.group = group.to_owned();
            item.description = match key {
                "!knowledge_preview" => crate::knowledge_setup::preview(cfg)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
                "knowledge.folders" if knowledge_config::mode(cfg) == KnowledgeMode::Local => {
                    "默认先放收件箱，右键可移入选定目录。".into()
                }
                "knowledge.layout" if cfg.get_str(key) == Some("simple") => {
                    "新材料放在 Wisland 内，保留原有目录。".into()
                }
                "knowledge.layout" if cfg.get_str(key) == Some("inbox") => {
                    "所有新笔记集中保存，留给你手动整理。".into()
                }
                _ => description(key).to_owned(),
            };
            item.control = match input {
                Bool => SettingControl::Toggle(if key == "system.autostart" {
                    wisland_win32::is_autostart_enabled()
                } else {
                    cfg.get_bool(key).unwrap_or(false)
                }),
                Choice(_) | Toggles(_) => SettingControl::Select,
                List | Json(_) | Secret => SettingControl::Dialog,
                Action if !key.starts_with('!') => SettingControl::Select,
                Action => SettingControl::Action,
                _ => SettingControl::Text,
            };
            let extra = match input {
                Choice(options) | Toggles(options) => options
                    .iter()
                    .map(|(k, l)| format!("{k} {l}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            };
            (item, extra)
        })
        .collect();
    if selected == "live" {
        out.insert(
            0,
            (
                row("", "字幕与 Anki 参数", "供整合版兼容使用".into(), false),
                String::new(),
            ),
        );
    }
    out
}

pub fn sync(draft: Option<&Draft>, live: &Config, view: &mut SettingsViewState) {
    let cfg = draft.map_or(live, |draft| &draft.config);
    let selected = category(view.category_idx);
    view.modified = draft.is_some_and(Draft::modified);

    let query = view.search.trim().to_lowercase();
    if query.is_empty() {
        view.matched_categories = None;
        view.rows = build_category_rows(selected, cfg, view)
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        return;
    }

    let tokens: Vec<&str> = query.split_whitespace().collect();
    let mut matched_rows = Vec::new();
    let mut matched_cats = Vec::new();
    for (cat_idx, &(cat_key, cat_title, _, _)) in SETTINGS_CATEGORIES.iter().enumerate() {
        let mut cat_hit = false;
        for (mut item, extra) in build_category_rows(cat_key, cfg, view) {
            let haystack = format!(
                "{} {} {} {} {} {} {} {}",
                cat_key,
                cat_title,
                item.group,
                item.label,
                item.description,
                item.value,
                item.key,
                extra
            )
            .to_lowercase();
            if tokens.iter().all(|tok| haystack.contains(tok)) {
                item.group = cat_title.to_owned();
                matched_rows.push(item);
                cat_hit = true;
            }
        }
        if cat_hit {
            matched_cats.push(cat_idx);
        }
    }
    view.matched_categories = Some(matched_cats);
    view.rows = matched_rows;
}

fn section_heading(key: &str) -> Option<&'static str> {
    Some(match key {
        "island.edge" => "位置与屏幕",
        "island.theme" => "主题与效果",
        "audio.click_enabled" => "声音反馈",
        "island.expand_mode" => "展开与收起",
        "island.compact_view" => "收起态",
        "island.pet_pack" => "小形象",
        "island.tab_order" => "板块",
        "hotkeys.toggle" => "快捷键",
        "media.auto_show" => "播放",
        "media.bilibili_bridge" => "B 站字幕",
        "media.lyrics_sources" => "歌词源",
        "media.priority" => "播放器识别",
        "notify.modules" => "消息模块",
        "notify.popup.enabled" => "桌面弹窗",
        "dsh.enabled" => "DeepSeek 桌面版",
        "notify.open.qq" => "打开应用",
        "mail.interval_s" => "邮件检查",
        "stocks.watchlist" => "自选",
        "stocks.interval" => "刷新与提醒",
        "stocks.research.api_url" => "个股研究",
        "weather.api_key" => "数据源",
        "weather.city" => "城市",
        "translate.engine" => "免费翻译引擎",
        "translate.source_language" => "语言与互译",
        "live.audio.source" => "声音来源",
        "live.models_dir" => "日语识别",
        "live.translate.enabled" => "字幕翻译",
        "learn.deck" => "单词本与 Anki",
        "clipboard.max" => "剪贴板",
        "launcher" => "启动器",
        "knowledge.vault" => "知识库",
        "knowledge.attachments" => "文件与关联",
        "knowledge.server_url" => "远程服务器（HTTPS）",
        "knowledge.ssh_host" => "远程服务器连接（SSH）",
        "knowledge.mineru_mode" => "文档解析（MinerU）",
        "knowledge.profile" => "整理偏好",
        "knowledge.organizer_enabled" => "整理与收集",
        "clash.config_dir" => "Clash Verge",
        "brightness.twinkle" => "亮度",
        "!open" => "配置文件",
        "!import" => "导入 / 导出",
        "!reset" => "恢复默认",
        _ => return None,
    })
}

fn description(key: &str) -> &'static str {
    match key {
        "island.edge" => "灵动岛贴在显示器的哪一条边，也可以直接拖动灵动岛。",
        "island.pos" => "0 = 最左或最上，1 = 最右或最下。拖动后自动记下位置。",
        "island.screen_name" => "多显示器时选择灵动岛所在的那一块。",
        "island.keep_on_top" => "开启后，灵动岛会显示在其他应用窗口前面。",
        "island.hug_fullscreen" => "全屏游戏或视频时贴到物理屏幕边缘。",
        "island.avoid_other_islands" => "遇到同一屏幕边缘的其他置顶浮窗时沿边让位。",
        "island.theme" => "跟随背景自动切换，或固定使用一套配色。",
        "island.motion" => "灵动保留完整动效；标准保留基础弹性；简约减少动效。",
        "island.renderer" => {
            "自动模式优先 GPU 硬件加速；WARP / 软件渲染内存极低，但高分屏动画可能掉帧。"
        }
        "island.gpu_preference" => "自动模式跟随桌面主显示显卡，可避免双显卡同时加载与跨卡拷贝。",
        "island.font_family" => "更改灵动岛字体，可预览或手动填写本机字体名称。",
        "island.font_color" => "更改灵动岛文字颜色。默认黑色在深色主题下自动反白。",
        "island.blur_fps" => "背景变化的采样频率。",
        "audio.click_enabled" => "单击灵动岛和切换标签时播放轻提示音。插件内容区保持安静。",
        "audio.click_volume" => "只控制界面点击声，0 为静音。",
        "audio.plugin_volume" => "设置插件播放音量的上限，不改变系统音量。",
        "island.expand_mode" => "悬停展开、常驻展开或保持收起。",
        "island.hover_expand" => "关闭后可以单击胶囊展开。",
        "island.compact_view" => "滚轮可以在时间天气、小形象、音乐和系统监控之间切换。",
        "island.pet_pack" => "收起态和主页共用。可选内置原版表情、侧眸追视包或本地自定义表情包。",
        "island.pet_fit" => "自定义表情图片在灵动岛胶囊和主页卡片里的显示方式，默认拉伸铺满。",
        "island.pet_cycle_s" => {
            "多图表情包默认每 10 秒切换一张，点击也会立即换下一张；填 0 仅手动切换。"
        }
        "!pet_pack_manage" => {
            "直接选图片制作新表情包、追加图片、导入 .wisp 追视包，或打开目录手动替换。"
        }
        "island.compact_cycle_items" => {
            "勾选要在收起态自动轮播的视图；取消全部或只留 1 项即停止轮播。"
        }
        "island.compact_cycle_durations" => {
            "分别设置每个轮播视图的停留秒数（1–600 秒），也可一键停用自动轮播。"
        }
        "island.hidden_tabs" => "主页与消息保留显示，其他页签可隐藏。",
        "media.auto_show" => "开始播放时让音乐视图自动出现在收起态。",
        "media.online_details" => {
            "缺失时用歌名和歌手并发查询已启用的曲库补全总时长与封面。可独立于歌词显示开启。"
        }
        "media.bilibili_bridge" => {
            "同步浏览器 B 站 CC/AI 字幕到灵动岛；无字幕的音乐视频自动清洗歌名匹配歌词。"
        }
        "media.bilibili_subtitle_mode" => {
            "多轨字幕时的显示方式；单语最简洁美观，双语超宽时会自动平滑滚动。"
        }
        "!bilibili_bridge_setup" => "打开本地引导页一键安装油猴脚本并查看实时连接状态。",
        "media.lyrics_sources" => "并发查询所有已启用歌词源并按先后顺序择优，可用 kugou、qq、netease、lrclib 和 custom。",
        "media.priority" => "播放器同时播放时，优先显示列表里靠前的播放器。",
        "notify.modules" => "选择消息页显示的来源。",
        "notify.body_preview" => "选择可以在提醒中显示正文的来源。",
        "notify.popup.position" => "桌面弹窗从指定位置向内堆叠。",
        "stocks.watchlist" => "支持沪深京 A 股、港股及美股代码，每行一项。",
        "stocks.research.api_url" => {
            "留空时由本机计算行情和分时指标。填写 TradingAgents HTTP 基址可获取多智能体研报。"
        }
        "stocks.pct_alert" => "当天涨跌幅达到设定值时提醒，0 表示关闭。",
        "weather.api_key" => "留空使用无需密钥的 Open-Meteo。",
        "weather.city" => "未绑定收起态城市时显示这里设置的城市。",
        "weather.cities" => "可增删城市，也可选填纬度、经度。",
        "weather.pinned_city" => "绑定后，收起态持续显示这座城市的天气。",
        "translate.engine" => {
            "无需 API Key，自动模式优先走极速 Google，失败自动回退国内直连的 Bing 微软翻译与 MyMemory。"
        }
        "translate.source_language" => "通常保持「自动检测」即可，也可在翻译页顶部一键切换。",
        "translate.target_language" => {
            "支持简体中文、英语、日语、韩语、法语、德语等 20 种常用语种。"
        }
        "translate.smart_flip" => "源语言为自动检测时，输入中文自动翻英语，输入外文自动翻中文。",
        "clipboard.max" => "置顶记录不计入保留条数。",
        "launcher" => "添加应用、快捷方式或文件到主页启动器。",
        "knowledge.mode" => "默认仅在本机收集，可选直连模型或自建服务。",
        "knowledge.vault" => "选择 Obsidian 仓库根目录或普通文件夹。",
        "knowledge.layout" => "展开高级设置后，还可选择经典 PARA 或平铺。",
        "knowledge.folders" => "勾选的目录名随任务提交。未勾选的目录不参与分类。",
        "knowledge.inbox" => "接收未分类的新笔记。可指定仓库内的子目录。",
        "knowledge.resources" => "经典 PARA 把普通资料按分类保存到这个目录下。",
        "knowledge.interview_questions" => {
            "开启面试拆题后，主问题和同一份材料中的其他问题都写到这里。"
        }
        "knowledge.interview_materials" => "没有提取出题目的面试材料存放在这里。默认与题目同目录。",
        "knowledge.attachments" => "保存原始材料，支持使用仓库已有的附件目录。",
        "knowledge.index" => "选择生成总索引的子目录，已有手动编辑会受保护。",
        "knowledge.template" => "仓库内 .md 文件，支持 {{title}}、{{summary}} 等占位符。",
        "knowledge.link_history" => "仅在本机匹配已选目录中的文件名，不读取旧笔记正文。",
        "knowledge.remember" => "右键移动后，下一次按首个标签优先归入相同目录。",
        "!knowledge_forget" => "只清除标签对应关系，保留全部笔记。",
        "!knowledge_advanced" => "附件、模板、整理偏好、解析和提交选项。",
        "knowledge.local_archive" => {
            "未启用 AI 时，自动把拖入的文件、截图或文字生成基础 Markdown 笔记存入输出目录。"
        }
        "!knowledge_llm_preset" => {
            "一键填入 DeepSeek、硅基流动、OpenAI 或本机 Ollama 的常用接口地址和默认模型。"
        }
        "knowledge.llm_base" => "兼容 OpenAI /chat/completions 的 API 基址（非本机请使用 HTTPS）。",
        "knowledge.llm_model" => {
            "如 deepseek-chat、gpt-4o-mini 或本机 Ollama 模型名；截图需支持视觉输入。"
        }
        "knowledge.llm_key" => {
            "切换模型地址会清空原密钥。云端密钥保存在本机 config.json，本机 Ollama 可留空。"
        }
        "knowledge.speech_model" => "留空跳过音频转写；如需转写录音，填同一接口支持的语音模型名。",
        "knowledge.mineru_mode" => {
            "启用后会将支持的文档和图片原件发送给所选 MinerU 服务。失败时回退本地解析。"
        }
        "knowledge.mineru_api_url" => {
            "自建 MinerU HTTP 服务基址（如 http://127.0.0.1:8000，自动调用 /file_parse）。"
        }
        "knowledge.mineru_token" => "MinerU 官方云端 v4 必填；自建服务仅在启用鉴权时填写。",
        "knowledge.server_url" => "云端知识服务地址（请使用 HTTPS）。",
        "knowledge.token" => "与服务端环境变量 KNOWLEDGE_TOKEN 一致的访问令牌。",
        "knowledge.ssh_remote_port" => {
            "远端回环地址的端口。Rust 知识服务默认 8767，旧版 Python 服务为 8766。"
        }
        "knowledge.ssh_key" => "点击选择用于 SSH 免密转发的私钥文件。",
        "knowledge.profile" => "调整 AI 提炼内容的侧重点和默认分类。",
        "knowledge.categories" => "每行一个目录名，最多 24 个。留空时使用领域预设。",
        "knowledge.custom_prompt" => {
            "可选的一句话长期偏好，例如「重点记录公式推导」「要点用英文输出」。"
        }
        "knowledge.interview_mode" => {
            "开启后新材料按面试题拆分，每题独立成篇；日常资料收集请关闭。"
        }
        "knowledge.organizer_enabled" => "关联 Wisland 收集的同主题笔记，并维护总索引。",
        "system.autostart" => {
            "随 Windows 登录自动在后台启动 Wisland（写入当前用户启动项，无需管理员权限）。"
        }
        "system.hardware_capsules" => {
            "插拔电源、低电量、外设连接及大写锁定切换时在灵动岛弹出胶囊提醒。"
        }
        "updates.github_repo" => {
            "与官方镜像并行检查。自定义仓库只用 GitHub，两项均留空可关闭检查。"
        }
        "updates.mirror_url" => "可填官方 IP 地址或签名相同的 HTTPS 镜像。留空只用 GitHub。",
        "knowledge.auto_upload" => "新材料先存本机，等待上传延迟后自动提交整理。",
        "!knowledge_health" => {
            "直连模式会发送一条简短测试消息，可能产生少量费用。其他模式检查目录或服务状态。"
        }
        "!diagnostics" => "导出含版本、脱敏配置与最近日志的诊断报告，并打开 logs 目录。",
        "!replay_onboarding" => "重新显示 3 步首次启动欢迎引导卡片。",
        "!import" => "从本地 JSON 配置文件导入并立即生效。",
        "!export" => "将当前配置导出到本机的新配置文件。",
        "!reset" => "使用出厂预设替换当前配置并立即生效。",
        _ => "",
    }
}

fn value_text(config: &Config, key: &str, input: Input) -> String {
    let raw = config.get(key).unwrap_or(&Value::Null);
    match (key, input) {
        (_, Bool) => if raw.as_bool().unwrap_or(false) {
            "开启"
        } else {
            "关闭"
        }
        .into(),
        (_, Secret) => {
            let value = config.get_str(key);
            if value.is_some_and(|v| !v.is_empty()) {
                "已配置"
            } else {
                "未配置"
            }
            .into()
        }
        (_, Choice(options)) => {
            let selected = raw.as_str().unwrap_or_default();
            options
                .iter()
                .find(|(v, _)| {
                    *v == selected
                        || key == "island.compact_view" && selected == "media" && *v == "music"
                })
                .map_or(selected, |(_, label)| *label)
                .into()
        }
        ("island.font_family", _) => typography::font_label(raw.as_str().unwrap_or_default()),
        ("island.font_color", _) => config.island().font_color.to_hex(),
        ("island.pet_pack", _) => pet_pack_label(raw.as_str().unwrap_or("classic")),
        ("!pet_pack_manage", _) => "选择图片 / 打开目录".into(),
        ("island.compact_cycle_durations", _) => compact_cycle_durations_label(config),
        ("translate.source_language", _) => language_label(raw.as_str().unwrap_or("auto")),
        ("translate.target_language", _) => language_label(raw.as_str().unwrap_or("zh-CN")),
        ("knowledge.mode", _) => {
            let m = knowledge_config::mode(config).as_str();
            KNOWLEDGE_MODES
                .iter()
                .find(|(k, _)| *k == m)
                .map_or(m, |(_, l)| *l)
                .into()
        }
        ("knowledge.layout", _) => {
            let vault = knowledge_config::vault_dir(config);
            let preset = wisland_knowledge::LayoutPreset::from_config(
                config.get_str(key).unwrap_or_default(),
                vault.as_deref(),
            );
            KNOWLEDGE_LAYOUTS
                .iter()
                .find(|(k, _)| *k == preset.as_str())
                .map_or("简洁模式", |(_, l)| *l)
                .into()
        }
        ("knowledge.profile", _) => {
            let p = raw.as_str().filter(|s| !s.is_empty()).unwrap_or("general");
            KNOWLEDGE_PROFILES
                .iter()
                .find(|(k, _)| *k == p)
                .map_or(p, |(_, l)| *l)
                .into()
        }
        ("knowledge.mineru_mode", _) => {
            let m = raw.as_str().filter(|s| !s.is_empty()).unwrap_or("off");
            MINERU_MODES
                .iter()
                .find(|(k, _)| *k == m)
                .map_or(m, |(_, l)| *l)
                .into()
        }
        ("knowledge.vault", _) => raw
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| {
                let path = PathBuf::from(wisland_win32::expand_env_vars(s));
                if wisland_knowledge::is_obsidian_vault(&path) {
                    format!("{s}  (Obsidian)")
                } else if path.is_dir() {
                    format!("{s}  (普通目录)")
                } else {
                    s.to_owned()
                }
            })
            .unwrap_or_else(|| "点击选择文件夹…".into()),
        ("knowledge.ssh_key", _) => raw
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("点击选择私钥…")
            .into(),
        ("knowledge.folders", _) => match raw.as_array().map_or(0, Vec::len) {
            0 => "选择目录…".into(),
            n => format!("已选 {n} 个"),
        },
        (
            "knowledge.inbox"
            | "knowledge.resources"
            | "knowledge.interview_questions"
            | "knowledge.interview_materials"
            | "knowledge.attachments"
            | "knowledge.index"
            | "knowledge.template",
            _,
        ) => {
            let dir = knowledge_config::vault_dir(config);
            let cfg = knowledge_config::vault_config(config, dir.as_deref());
            match key {
                "knowledge.inbox" => cfg.inbox_folder().into(),
                "knowledge.resources" => cfg.resource_folder().into(),
                "knowledge.interview_questions" => cfg.interview_folder().into(),
                "knowledge.interview_materials" => cfg.interview_material_folder().into(),
                "knowledge.attachments" => cfg.attachment_folder().into(),
                "knowledge.index" => cfg.index_path().into(),
                _ => raw
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("默认模板")
                    .into(),
            }
        }
        ("!knowledge_forget", _) => "清除…".into(),
        ("!knowledge_preview", _) => "查看路径".into(),
        ("!knowledge_llm_preset", _) => match config
            .get_str("knowledge.llm_base")
            .unwrap_or_default()
            .trim_end_matches('/')
        {
            "https://api.deepseek.com" => "DeepSeek",
            "https://api.siliconflow.cn/v1" => "硅基流动",
            "https://api.openai.com/v1" => "OpenAI",
            "http://127.0.0.1:11434/v1" => "本机 Ollama",
            _ => "自定义服务",
        }
        .into(),
        ("weather.cities" | "launcher" | "mail.imap", _) | (_, List | Toggles(_)) => {
            match raw.as_array().map_or(0, Vec::len) {
                0 => "未添加".into(),
                count => format!("{count} 项"),
            }
        }
        ("weather.pinned_city", _) => raw["name"].as_str().unwrap_or("跟随默认").into(),
        ("island.screen_name", _) => raw
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("按显示器编号")
            .into(),
        (_, Integer(..) | Decimal(..)) => raw
            .as_f64()
            .map_or_else(|| "默认".into(), |v| format!("{v}")),
        (_, Json(_)) => "编辑".into(),
        ("!bilibili_bridge_setup", _) => "打开引导页".into(),
        ("!check_update", _) => format!("立即检查（当前 v{}）", env!("CARGO_PKG_VERSION")),
        (_, Action) if key.starts_with('!') => "打开".into(),
        _ if key.starts_with("notify.open.") => raw
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or("自动识别（可留空）")
            .into(),
        _ => raw
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or("未设置")
            .into(),
    }
}

pub fn choose(owner: &IslandWindow, choices: &[String]) -> Option<usize> {
    let items: Vec<_> = choices
        .iter()
        .enumerate()
        .take(100)
        .map(|(index, label)| TrayMenuItem::Command {
            id: (index + 1) as u16,
            label: label.clone(),
        })
        .collect();
    owner.choose_menu(&items).map(|id| usize::from(id) - 1)
}

// Standalone executables and the minimal updater archive have no docs directory.
// Keep the fallback read-only and compile it from the same files as the ZIP.
fn open_plugin_guide(root: &Path, open: impl FnOnce(&str) -> bool, show: impl FnOnce(&str)) {
    let guide = root.join("docs").join("PLUGIN_DEV.md");
    if guide.is_file() && open(&guide.to_string_lossy()) {
        return;
    }
    show(concat!(
        include_str!("../../../docs/PLUGIN_DEV.md"),
        "\n\n## 计数器示例文件\n\n将以下两段内容分别保存到同一个空文件夹。\n\nmanifest.json\n\n",
        include_str!("../../../examples/plugin-counter/manifest.json"),
        "\n\nmain.rhai\n\n",
        include_str!("../../../examples/plugin-counter/main.rhai"),
    ));
}

pub fn edit(
    key: &str,
    view: &SettingsViewState,
    draft: &mut Draft,
    path: &Path,
    owner: &IslandWindow,
) -> Result<(), String> {
    let cfg = &mut draft.config;
    match key {
        "!bilibili_bridge_setup" => {
            if !launch_app(crate::bilibili_bridge::BRIDGE_URL) {
                return Err("无法打开 B 站字幕脚本引导页".into());
            }
        }
        "!open_plugins_dir" => {
            let dir = crate::plugin_runtime::plugins_dir();
            let _ = std::fs::create_dir_all(&dir);
            if !launch_app(&dir.to_string_lossy()) {
                return Err("无法打开 plugins 目录".into());
            }
        }
        "!open_plugin_guide" => {
            let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            open_plugin_guide(&root, launch_app, |text| {
                wisland_win32::view_text(owner.hwnd(), "插件开发指南", text)
            });
        }
        key if key.starts_with("!plugin_toggle:") => {
            let plugin_id = &key["!plugin_toggle:".len()..];
            let mut hidden = crate::config_sync::extract_string_list(cfg, "island.hidden_tabs");
            if let Some(pos) = hidden.iter().position(|h| h == plugin_id) {
                hidden.remove(pos);
            } else {
                hidden.push(plugin_id.to_owned());
            }
            cfg.set(
                "island.hidden_tabs",
                Value::Array(hidden.into_iter().map(Value::String).collect()),
            );
        }
        "!open" => {
            if !path.is_file() {
                return Err("请先保存设置以生成配置文件".into());
            }
            if !launch_app(
                &path
                    .canonicalize()
                    .map_err(|e| e.to_string())?
                    .to_string_lossy(),
            ) {
                return Err("无法打开配置文件".into());
            }
        }
        "!folder" => {
            if let Ok(directory) = std::env::current_dir() {
                let _ = launch_app(&directory.to_string_lossy());
            }
        }
        "!diagnostics" => {
            let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let out = crate::diagnostics::export_diagnostics(&draft.config, &base)?;
            if let Some(dir) = out.parent() {
                let _ = launch_app(&dir.to_string_lossy());
            }
        }
        "!replay_onboarding" => {
            cfg.set("island.onboarding_done", json!(false));
        }
        "!reload" => {
            draft.config = Config::read(path).map_err(|e| e.to_string())?;
            draft.replace = true;
        }
        "!import" | "!export" => {
            let title = if key == "!import" {
                "导入配置文件路径"
            } else {
                "导出配置文件路径"
            };
            let Some(file) = prompt_text(owner.hwnd(), title, "", false) else {
                return Ok(());
            };
            if file.trim().is_empty() {
                return Ok(());
            }
            let file = PathBuf::from(file.trim().trim_matches('"'));
            if key == "!import" {
                draft.config = Config::read(&file).map_err(|e| e.to_string())?;
                draft.replace = true;
            } else {
                if file.exists() {
                    return Err("请选择新的备份文件路径".into());
                }
                draft.config.save(&file).map_err(|e| e.to_string())?;
            }
        }
        "!reset" => {
            if choose(
                owner,
                &["将设置恢复默认（保存后生效）".into(), "取消".into()],
            ) == Some(0)
            {
                draft.config = Config::default();
                draft.replace = true;
            }
        }
        "island.screen_name" => {
            let names = IslandWindow::monitor_names();
            let labels: Vec<_> = names
                .iter()
                .enumerate()
                .map(|(index, name)| format!("显示器 {}  {name}", index + 1))
                .collect();
            if let Some(index) = choose(owner, &labels) {
                cfg.set(key, json!(names[index]));
                cfg.set("island.screen", json!(index));
            }
        }
        "island.font_family" => {
            if let Some(name) =
                typography::choose_font(owner, cfg.get_str(key).unwrap_or_default())?
            {
                cfg.set(key, json!(name));
            }
        }
        "island.font_color" => {
            if let Some(color) = typography::choose_color(owner, cfg.island().font_color)? {
                cfg.set(key, json!(color.to_hex()));
            }
        }
        "knowledge.vault"
        | "knowledge.layout"
        | "knowledge.folders"
        | "knowledge.attachments"
        | "knowledge.inbox"
        | "knowledge.resources"
        | "knowledge.interview_questions"
        | "knowledge.interview_materials"
        | "knowledge.index"
        | "knowledge.template"
        | "!knowledge_preview"
        | "!knowledge_forget" => {
            crate::knowledge_setup::edit(owner, cfg, key, view.knowledge_advanced)?;
        }
        "knowledge.ssh_key" => {
            if let Some(file) = wisland_win32::pick_open_file(owner.hwnd(), "选择 SSH 私钥文件")
            {
                cfg.set(key, json!(file));
            }
        }
        "!knowledge_llm_preset" => {
            let presets: &[(&str, &str, &str)] = &[
                (
                    "DeepSeek 官方（推荐）",
                    "https://api.deepseek.com",
                    "deepseek-chat",
                ),
                (
                    "硅基流动（SiliconFlow）",
                    "https://api.siliconflow.cn/v1",
                    "Qwen/Qwen2.5-72B-Instruct",
                ),
                ("OpenAI 官方", "https://api.openai.com/v1", "gpt-4o-mini"),
                (
                    "本机 Ollama（免 Key）",
                    "http://127.0.0.1:11434/v1",
                    "qwen2.5:7b",
                ),
            ];
            let labels: Vec<String> = presets.iter().map(|(l, _, _)| (*l).to_owned()).collect();
            if let Some(idx) = choose(owner, &labels) {
                let (_, base, model) = presets[idx];
                knowledge_config::set_field(cfg, "knowledge.llm_base", json!(base));
                cfg.set("knowledge.llm_model", json!(model));
            }
        }
        "island.pet_pack" => choose_pet_pack(owner, cfg),
        "!pet_pack_manage" => manage_pet_packs(owner, cfg)?,
        "island.compact_cycle_durations" => edit_compact_cycle_durations(owner, cfg)?,
        "weather.cities" => crate::weather_ui::edit_cities(owner, cfg)?,
        "weather.pinned_city" => crate::weather_ui::choose_pin(owner, cfg),
        "mail.imap" => edit_mail(owner, cfg)?,
        "launcher" => edit_launcher(owner, cfg)?,
        "translate.source_language" => {
            let mut choices = vec!["自动检测".to_owned()];
            choices.extend(LANGUAGES.iter().map(|l| l.label.to_owned()));
            if let Some(index) = choose(owner, &choices) {
                let code = if index == 0 {
                    "auto"
                } else {
                    LANGUAGES[index - 1].code
                };
                cfg.set(key, json!(code));
            }
        }
        "translate.target_language" => {
            let choices: Vec<String> = LANGUAGES.iter().map(|l| l.label.to_owned()).collect();
            if let Some(index) = choose(owner, &choices) {
                cfg.set(key, json!(LANGUAGES[index].code));
            }
        }
        "system.autostart" => {
            let next = !wisland_win32::is_autostart_enabled();
            wisland_win32::set_autostart_enabled(next)?;
            cfg.set(key, json!(next));
        }
        _ => {
            let Some((_, label, input)) = find_field(key, view, cfg) else {
                return Ok(());
            };
            if let Some(value) = field_value(owner, cfg, key, label, input)? {
                if !crate::knowledge_setup::allow_change(owner, key, &value, cfg) {
                    return Ok(());
                }
                knowledge_config::set_field(cfg, key, value);
                if key == "island.expand_mode" {
                    cfg.set("island.pinned", json!(cfg.get_str(key) == Some("always")));
                }
                if key == "island.compact_cycle_items" {
                    let count = cfg
                        .get("island.compact_cycle_items")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    if count >= 2 && cfg.get_u64("island.auto_cycle_s").unwrap_or(30) == 0 {
                        cfg.set("island.auto_cycle_s", json!(30));
                    } else if count == 0 {
                        cfg.set("island.auto_cycle_s", json!(0));
                    }
                }
                if key == "weather.city" {
                    cfg.set("weather.lat", Value::Null);
                    cfg.set("weather.lon", Value::Null);
                }
            }
        }
    }
    Ok(())
}

fn field_value(
    owner: &IslandWindow,
    cfg: &Config,
    key: &str,
    label: &str,
    input: Input,
) -> Result<Option<Value>, String> {
    let current = cfg.get(key).unwrap_or(&Value::Null);
    match input {
        Bool => Ok(Some(json!(!current.as_bool().unwrap_or(false)))),
        Choice(choices) => Ok(choose(
            owner,
            &choices
                .iter()
                .map(|(_, label)| (*label).into())
                .collect::<Vec<_>>(),
        )
        .map(|i| json!(choices[i].0))),
        Toggles(choices) => {
            let mut values: Vec<Value> = current.as_array().cloned().unwrap_or_default();
            let labels: Vec<_> = choices
                .iter()
                .map(|(key, label)| {
                    format!(
                        "{}  {label}",
                        if values.iter().any(|item| item == *key) {
                            "✓"
                        } else {
                            "○"
                        }
                    )
                })
                .collect();
            let Some(index) = choose(owner, &labels) else {
                return Ok(None);
            };
            let (key, _) = choices[index];
            if let Some(i) = values.iter().position(|value| value == key) {
                values.remove(i);
            } else {
                values.push(json!(key));
            }
            Ok(Some(json!(values)))
        }
        List => {
            let initial = current
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\r\n");
            Ok(prompt_list(owner.hwnd(), label, &initial).map(|value| {
                let mut seen = BTreeSet::new();
                json!(
                    value
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty() && seen.insert(*line))
                        .collect::<Vec<_>>()
                )
            }))
        }
        Json(array) => {
            let initial = if current.is_null() {
                if array { "[]".into() } else { "{}".into() }
            } else {
                serde_json::to_string_pretty(current).unwrap_or_default()
            };
            let Some(value) = prompt_text(owner.hwnd(), label, &initial, true) else {
                return Ok(None);
            };
            let value: Value = serde_json::from_str(value.trim()).map_err(|_| "JSON 格式无效")?;
            if (array && !value.is_array()) || (!array && !value.is_object()) {
                return Err("配置结构无效".into());
            }
            Ok(Some(value))
        }
        Secret => Ok(prompt_secret(owner.hwnd(), label).map(|value| json!(value.trim()))),
        Text | Integer(..) | Decimal(..) => {
            let initial = if current.is_number() {
                current.to_string()
            } else {
                current.as_str().unwrap_or_default().into()
            };
            let Some(value) = prompt_text(owner.hwnd(), label, &initial, false) else {
                return Ok(None);
            };
            let value = value.trim();
            match input {
                Integer(min, max) => value
                    .parse::<u64>()
                    .ok()
                    .filter(|value| (min..=max).contains(value))
                    .map(|value| Some(json!(value)))
                    .ok_or_else(|| format!("请输入 {min}–{max} 的整数")),
                Decimal(min, max) => value
                    .parse::<f64>()
                    .ok()
                    .filter(|value| (min..=max).contains(value))
                    .map(|value| Some(json!(value)))
                    .ok_or_else(|| format!("请输入 {min}–{max} 的数值")),
                _ => Ok(Some(json!(value))),
            }
        }
        Action => Ok(None),
    }
}

pub fn apply(
    draft: &Draft,
    config: &Config,
    path: &Path,
    owner: &IslandWindow,
    hotkeys: &mut HotkeyManager,
    knowledge: Option<&wisland_knowledge::KnowledgeStore>,
) -> Result<Config, String> {
    let next = draft.candidate(config);
    validate(&next, config)?;
    if !draft.replace && &next == config {
        return Ok(next);
    }
    let changed: Vec<_> = HOTKEYS
        .iter()
        .copied()
        .filter(|(key, _, _)| config.get_str(key) != next.get_str(key))
        .collect();
    for &(_, _, id) in &changed {
        hotkeys.unregister(owner.hwnd(), id);
    }
    let result = (|| {
        for &(key, label, id) in &changed {
            let spec = next.get_str(key).unwrap_or_default();
            if !spec.is_empty() && !hotkeys.register(owner.hwnd(), id, spec) {
                return Err(format!("{label}热键已被占用"));
            }
        }
        let save = || {
            let res = if draft.replace {
                next.replace_file(path)
            } else {
                next.save(path)
            };
            res.map_err(|error| format!("设置保存失败：{error}"))
        };
        if knowledge_config::destination_changed(config, &next) {
            // The UI queue may never have been opened, or may have been evicted.
            // Changing servers must still hold pending uploads before saving.
            let temporary;
            let store = if let Some(store) = knowledge {
                store
            } else {
                temporary = wisland_knowledge::KnowledgeStore::open_queue(Path::new(
                    crate::resources::KNOWLEDGE_DIR,
                ))
                .map_err(|error| format!("无法检查待上传的知识库队列：{error}"))?;
                &temporary
            };
            let mut written = false;
            if let Err(error) = store.hold_pending_while(|| {
                save()?;
                written = true;
                Ok(())
            }) {
                if written {
                    config
                        .save(path)
                        .map_err(|restore| format!("{error}，回退配置失败：{restore}"))?;
                }
                return Err(error);
            }
            Ok(())
        } else {
            save()
        }
    })();
    if let Err(error) = result {
        for &(_, _, id) in &changed {
            hotkeys.unregister(owner.hwnd(), id);
        }
        for &(key, _, id) in &changed {
            if let Some(spec) = config.get_str(key).filter(|value| !value.is_empty()) {
                let _ = hotkeys.register(owner.hwnd(), id, spec);
            }
        }
        return Err(error);
    }
    Ok(next)
}

fn validate(config: &Config, previous: &Config) -> Result<(), String> {
    if HOTKEYS
        .iter()
        .any(|(key, _, _)| config.get(key) != previous.get(key))
    {
        let mut seen = BTreeSet::new();
        for &(key, label, _) in HOTKEYS {
            let spec = config.get_str(key).unwrap_or_default();
            if spec.is_empty() {
                continue;
            }
            let (mods, vk) = parse_hotkey(spec).ok_or_else(|| format!("{label}热键格式无效"))?;
            if mods & 0xf == 0 && !(0x70..=0x87).contains(&vk) {
                return Err(format!("{label}需要修饰键，F1–F24 可单独使用"));
            }
            if !seen.insert((mods, vk)) {
                return Err("全局热键重复".into());
            }
        }
    }
    if config.get("knowledge") != previous.get("knowledge") {
        let mode = knowledge_config::mode(config);
        if mode != KnowledgeMode::Local {
            let categories =
                crate::config_sync::extract_string_list(config, "knowledge.categories");
            if categories.len() > wisland_knowledge::vault::MAX_CATEGORIES
                || categories
                    .iter()
                    .any(|item| wisland_knowledge::vault::sanitize_category(item).is_none())
            {
                return Err(
                    "最多填写 24 个分类，每个目录名不超过 32 字，且不能包含路径或保留字符".into(),
                );
            }
            if config
                .get_str("knowledge.custom_prompt")
                .is_some_and(|s| s.chars().count() > 400)
            {
                return Err("整理偏好说明最多 400 字".into());
            }
        }
        if mode == KnowledgeMode::Server
            && let Some(url) = config
                .get_str("knowledge.server_url")
                .filter(|v| !v.trim().is_empty())
        {
            wisland_knowledge::client::validate_server_url(url)
                .map_err(|error| error.to_string())?;
        }
        if mode == KnowledgeMode::Direct {
            if let Some(url) = config
                .get_str("knowledge.llm_base")
                .filter(|v| !v.trim().is_empty())
            {
                wisland_knowledge::client::validate_server_url(url)
                    .map_err(|error| error.to_string())?;
            }
            if config.get_str("knowledge.mineru_mode") == Some("self_hosted")
                && let Some(url) = config
                    .get_str("knowledge.mineru_api_url")
                    .filter(|v| !v.trim().is_empty())
            {
                wisland_knowledge::client::validate_server_url(url)
                    .map_err(|error| error.to_string())?;
            }
        }
        if let Some(vault) = config
            .get_str("knowledge.vault")
            .filter(|v| !v.trim().is_empty())
            && !PathBuf::from(wisland_win32::expand_env_vars(vault)).is_dir()
        {
            return Err("输出目录不存在，请重新选择文件夹".into());
        }
    }
    Ok(())
}

fn edit_launcher(owner: &IslandWindow, cfg: &mut Config) -> Result<(), String> {
    let mut current = cfg
        .get("launcher")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut labels = vec!["添加启动器".into()];
    labels.extend(
        current
            .iter()
            .map(|value| value["name"].as_str().unwrap_or("未命名").into()),
    );
    let Some(index) = choose(owner, &labels) else {
        return Ok(());
    };
    if index != 0 {
        match choose(owner, &["编辑".into(), "移除".into()]) {
            Some(1) => {
                current.remove(index - 1);
                cfg.set("launcher", json!(current));
                return Ok(());
            }
            Some(0) => {}
            _ => return Ok(()),
        }
    }
    let mut entry = if index == 0 {
        json!({})
    } else {
        current[index - 1].clone()
    };
    let Some(name) = prompt_text(
        owner.hwnd(),
        "启动器名称",
        entry["name"].as_str().unwrap_or_default(),
        false,
    ) else {
        return Ok(());
    };
    let Some(path) = prompt_text(
        owner.hwnd(),
        "程序、文件或快捷方式路径",
        entry["path"].as_str().unwrap_or_default(),
        false,
    ) else {
        return Ok(());
    };
    if name.trim().is_empty() || path.trim().is_empty() {
        return Err("名称和路径不能为空".into());
    }
    entry["name"] = json!(name.trim());
    entry["path"] = json!(path.trim());
    if index == 0 {
        current.push(entry);
    } else {
        current[index - 1] = entry;
    }
    cfg.set("launcher", json!(current));
    Ok(())
}

fn edit_mail(owner: &IslandWindow, cfg: &mut Config) -> Result<(), String> {
    let mut current = cfg
        .get("mail.imap")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut labels = vec!["添加 IMAP 账户".into()];
    labels.extend(
        current
            .iter()
            .map(|value| value["user"].as_str().unwrap_or("未命名").into()),
    );
    let Some(index) = choose(owner, &labels) else {
        return Ok(());
    };
    if index != 0 {
        match choose(owner, &["编辑".into(), "移除账户".into()]) {
            Some(1) => {
                current.remove(index - 1);
                cfg.set("mail.imap", json!(current));
                return Ok(());
            }
            Some(0) => {}
            _ => return Ok(()),
        }
    }
    let mut entry = if index == 0 {
        json!({"port":993,"enabled":true,"password":""})
    } else {
        current[index - 1].clone()
    };
    for (key, title) in [("host", "IMAP 服务器"), ("user", "邮箱账号")] {
        let Some(value) = prompt_text(
            owner.hwnd(),
            title,
            entry[key].as_str().unwrap_or_default(),
            false,
        ) else {
            return Ok(());
        };
        if value.trim().is_empty() {
            return Err("服务器和邮箱账号不能为空".into());
        }
        entry[key] = json!(value.trim());
    }
    let Some(port) = prompt_text(
        owner.hwnd(),
        "IMAP 端口",
        &entry["port"].as_u64().unwrap_or(993).to_string(),
        false,
    ) else {
        return Ok(());
    };
    entry["port"] = json!(
        port.trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or("端口须在 1–65535")?
    );
    if let Some(secret) = prompt_secret(owner.hwnd(), "IMAP 授权码（取消保留原值）") {
        entry["password"] = json!(secret);
    }
    if let Some(state) = choose(owner, &["启用账户".into(), "停用账户".into()]) {
        entry["enabled"] = json!(state == 0);
    }
    if index == 0 {
        current.push(entry);
    } else {
        current[index - 1] = entry;
    }
    cfg.set("mail.imap", json!(current));
    Ok(())
}

fn pack_description(info: &wisland_render::pet_pack::PetPackInfo) -> String {
    use wisland_render::pet_pack::{BUILTIN_GAZE_ID, PetPackKind};
    if info.id == BUILTIN_GAZE_ID {
        return format!("侧眸（内置追视包 · {} 张）", info.frame_count);
    }
    let kind = match info.kind {
        PetPackKind::Wisp => " · 追视包",
        PetPackKind::Images => "",
    };
    format!("{}（{} 张{kind}）", info.id, info.frame_count)
}

fn pet_pack_label(selected: &str) -> String {
    let trimmed = selected.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("classic") {
        return "原版表情（内置预设）".into();
    }
    let packs = wisland_render::pet_pack::list_packs();
    if let Some(info) = packs.iter().find(|p| p.id == trimmed) {
        pack_description(info)
    } else {
        format!("{trimmed}（未找到，将使用原版）")
    }
}

fn choose_pet_pack(owner: &IslandWindow, cfg: &mut Config) {
    let current = cfg.get_str("island.pet_pack").unwrap_or("classic").trim();
    let packs = wisland_render::pet_pack::list_packs();
    let mut ids = vec!["classic".to_owned()];
    let mut labels = vec![format!(
        "{}  原版表情（内置预设）",
        if current.is_empty() || current.eq_ignore_ascii_case("classic") {
            "✓"
        } else {
            "○"
        }
    )];
    for info in packs {
        let mark = if current == info.id { "✓" } else { "○" };
        labels.push(format!("{mark}  {}", pack_description(&info)));
        ids.push(info.id);
    }
    if let Some(index) = choose(owner, &labels) {
        cfg.set("island.pet_pack", json!(ids[index]));
    }
}

fn validate_pack_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 48 {
        return Err("表情包名称长度须为 1–48 个字符".into());
    }
    if name.eq_ignore_ascii_case("classic") {
        return Err("不能使用保留名称 classic".into());
    }
    if name.starts_with('.')
        || name.contains("..")
        || name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err("表情包名称不能包含路径或特殊符号".into());
    }
    Ok(name.to_owned())
}

fn copy_images_into_pack(target_dir: &Path, files: &[String]) -> Result<usize, String> {
    std::fs::create_dir_all(target_dir).map_err(|e| format!("无法创建表情包目录：{e}"))?;
    let mut copied = 0usize;
    for raw in files {
        let src = Path::new(raw);
        if !src.is_file() || !wisland_render::pet_pack::is_supported_image_ext(src) {
            continue;
        }
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("expr");
        let ext = src.extension().and_then(|s| s.to_str()).unwrap_or("png");
        let mut dest = target_dir.join(format!("{stem}.{ext}"));
        let mut suffix = 1u32;
        while dest.exists() {
            dest = target_dir.join(format!("{stem}_{suffix}.{ext}"));
            suffix += 1;
        }
        std::fs::copy(src, &dest).map_err(|e| format!("复制图片失败：{e}"))?;
        copied += 1;
    }
    if copied == 0 {
        return Err("未选中支持的图片文件（支持 PNG / JPG / WebP / BMP）".into());
    }
    Ok(copied)
}

fn manage_pet_packs(owner: &IslandWindow, cfg: &mut Config) -> Result<(), String> {
    let current = cfg
        .get_str("island.pet_pack")
        .unwrap_or("classic")
        .trim()
        .to_owned();
    let packs = wisland_render::pet_pack::list_packs();
    let current_is_image_pack = packs
        .iter()
        .any(|p| p.id == current && p.kind == wisland_render::pet_pack::PetPackKind::Images);
    let mut actions = vec![
        "从图片创建新表情包（支持多选）".to_owned(),
        "导入 .wisp 追视表情包".to_owned(),
        "打开表情包目录（手动替换 / 整理）".to_owned(),
    ];
    if current_is_image_pack {
        actions.insert(1, format!("向当前表情包「{current}」追加图片"));
    }
    let Some(choice) = choose(owner, &actions) else {
        return Ok(());
    };
    let dir = wisland_render::pet_pack::pet_packs_dir();
    let adjusted = if current_is_image_pack {
        choice
    } else if choice >= 1 {
        choice + 1
    } else {
        choice
    };
    match adjusted {
        0 => {
            let Some(name_input) = prompt_text(owner.hwnd(), "新建表情包名称", "我的表情", false)
            else {
                return Ok(());
            };
            let name = validate_pack_name(&name_input)?;
            let files = pick_open_files(owner.hwnd(), "选择表情图片（可按 Ctrl / Shift 多选）");
            if files.is_empty() {
                return Ok(());
            }
            copy_images_into_pack(&dir.join(&name), &files)?;
            wisland_render::pet_pack::mark_dirty();
            cfg.set("island.pet_pack", json!(name));
        }
        1 => {
            let files = pick_open_files(owner.hwnd(), "选择要追加的表情图片（可多选）");
            if files.is_empty() {
                return Ok(());
            }
            copy_images_into_pack(&dir.join(&current), &files)?;
            wisland_render::pet_pack::mark_dirty();
            cfg.set("island.pet_pack", json!(current));
        }
        2 => {
            let Some(file) = pick_open_file(owner.hwnd(), "选择 .wisp 追视表情包") else {
                return Ok(());
            };
            let src = Path::new(&file);
            if !src.is_file() || !wisland_render::pet_pack::is_wisp_ext(src) {
                return Err("请选择有效的 .wisp 文件".into());
            }
            let default_name = src
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("custom_gaze");
            let Some(name_input) = prompt_text(owner.hwnd(), "追视表情包名称", default_name, false)
            else {
                return Ok(());
            };
            let name = validate_pack_name(&name_input)?;
            let target_dir = dir.join(&name);
            std::fs::create_dir_all(&target_dir).map_err(|e| format!("无法创建表情包目录：{e}"))?;
            std::fs::copy(src, target_dir.join("gaze.wisp"))
                .map_err(|e| format!("复制 .wisp 失败：{e}"))?;
            wisland_render::pet_pack::mark_dirty();
            cfg.set("island.pet_pack", json!(name));
        }
        3 => {
            let _ = std::fs::create_dir_all(&dir);
            if !launch_app(&dir.to_string_lossy()) {
                return Err("无法打开表情包目录".into());
            }
        }
        _ => {}
    }
    Ok(())
}

const COMPACT_CYCLE_VIEWS: &[(&str, &str, u64)] = &[
    ("pet", "小形象", 30),
    ("clock", "时间天气", 20),
    ("monitor", "系统监控", 10),
    ("music", "正在播放", 15),
];

fn compact_cycle_durations_label(cfg: &Config) -> String {
    let schedule = crate::frame_loop::CompactCycleSchedule::from_config(cfg);
    if schedule.entries.len() < 2 {
        return "已停用自动轮播".into();
    }
    schedule
        .entries
        .iter()
        .map(|entry| {
            let name = match entry.mode {
                wisland_render::CompactViewMode::Pet => "小形象",
                wisland_render::CompactViewMode::Clock => "时间",
                wisland_render::CompactViewMode::Monitor => "监控",
                wisland_render::CompactViewMode::Media => "播放",
                _ => "视图",
            };
            format!("{name} {}s", entry.seconds)
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn edit_compact_cycle_durations(owner: &IslandWindow, cfg: &mut Config) -> Result<(), String> {
    let mut map = cfg
        .get("island.compact_cycle_durations")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let enabled = cfg.get_u64("island.auto_cycle_s").unwrap_or(30) > 0;
    let mut labels: Vec<String> = COMPACT_CYCLE_VIEWS
        .iter()
        .map(|(k, label, default_s)| {
            let secs = map.get(*k).and_then(Value::as_u64).unwrap_or(*default_s);
            format!("{label}：{secs} 秒")
        })
        .collect();
    labels.push(if enabled {
        "停用自动轮播".into()
    } else {
        "启用自动轮播".into()
    });
    labels.push("恢复默认（30 / 20 / 10 秒）".into());
    let Some(idx) = choose(owner, &labels) else {
        return Ok(());
    };
    if idx < COMPACT_CYCLE_VIEWS.len() {
        let (k, label, default_s) = COMPACT_CYCLE_VIEWS[idx];
        let current = map.get(k).and_then(Value::as_u64).unwrap_or(default_s);
        let Some(input) = prompt_text(
            owner.hwnd(),
            &format!("{label}停留秒数（1–600，填 0 跳过）"),
            &current.to_string(),
            false,
        ) else {
            return Ok(());
        };
        let secs = input
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|v| *v <= 600)
            .ok_or("请输入 0–600 之间的整数")?;
        map.insert(k.to_owned(), json!(secs));
        cfg.set("island.compact_cycle_durations", Value::Object(map));
        if secs > 0 && !enabled {
            cfg.set("island.auto_cycle_s", json!(30));
        }
    } else if idx == COMPACT_CYCLE_VIEWS.len() {
        cfg.set("island.auto_cycle_s", json!(if enabled { 0 } else { 30 }));
    } else {
        cfg.set("island.auto_cycle_s", json!(30));
        cfg.set(
            "island.compact_cycle_items",
            json!(["pet", "clock", "monitor"]),
        );
        cfg.set(
            "island.compact_cycle_durations",
            json!({"pet": 30, "clock": 20, "monitor": 10, "music": 15}),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_gaze_preset_cannot_be_overwritten_by_local_imports() {
        let id = wisland_render::pet_pack::BUILTIN_GAZE_ID;
        assert_eq!(pet_pack_label(id), "侧眸（内置追视包 · 10 张）");
        assert!(validate_pack_name(id).is_err());
        assert!(validate_pack_name("侧眸").is_ok());
    }

    #[test]
    fn all_categories_are_populated_and_the_presets_are_selectable() {
        let cfg = Config::default();
        for (index, &(name, _, _, _)) in SETTINGS_CATEGORIES.iter().enumerate() {
            let mut view = SettingsViewState {
                category_idx: index,
                ..Default::default()
            };
            sync(None, &cfg, &mut view);
            assert!(!view.rows.is_empty(), "{name}");
        }
        let count = |catalog: &[Field], field: &str| {
            catalog.iter().find_map(|(key, _, kind)| {
                if *key == field
                    && let Choice(choices) = kind
                {
                    Some(choices.len())
                } else {
                    None
                }
            })
        };
        assert_eq!(count(LOOK, "island.theme"), Some(5));
        assert_eq!(count(LOOK, "island.motion"), Some(3));
        assert_eq!(count(LOOK, "island.pet_fit"), Some(3));
        assert_eq!(count(LOOK, "island.gpu_preference"), Some(3));
        assert_eq!(count(NOTIFY, "notify.popup.position"), Some(6));
    }

    #[test]
    fn stock_editors_use_dialogs_without_exposing_the_token() {
        let mut cfg = Config::default();
        cfg.set("stocks.research.api_token", json!("test-secret"));
        let mut view = SettingsViewState {
            category_idx: SETTINGS_CATEGORIES
                .iter()
                .position(|c| c.0 == "stocks")
                .unwrap(),
            ..Default::default()
        };
        sync(None, &cfg, &mut view);
        let draft = Draft::new(&cfg);
        for key in [
            "stocks.research.api_token",
            "stocks.watchlist",
            "stocks.alerts",
        ] {
            let row = view.rows.iter().find(|r| r.key == key).unwrap();
            assert_eq!(row.control, SettingControl::Dialog);
            assert!(inline_text(key, &view, &draft).is_none());
            assert!(!row.value.contains("test-secret"));
        }
    }

    #[test]
    fn draft_keeps_live_changes_in_other_fields_and_rejects_conflicting_hotkeys() {
        let original = Config::default();
        let mut draft = Draft::new(&original);
        draft.config.set("island.theme", json!("sky"));
        let mut active = original.clone();
        active.set("island.pos", json!(0.9));
        active.set("stocks.fund_code", json!("000001"));
        let result = draft.candidate(&active);
        assert_eq!(result.get_f64("island.pos"), Some(0.9));
        assert_eq!(result.get_str("stocks.fund_code"), Some("000001"));
        assert_eq!(result.get_str("island.theme"), Some("sky"));
        assert_ne!(result, draft.config);
        draft.config.set("hotkeys.clipboard", json!("ctrl+ALT+i"));
        assert!(validate(&draft.config, &original).is_err());
    }

    #[test]
    fn plugin_guide_opens_local_file_or_shows_embedded_example() {
        let root = std::env::temp_dir().join(format!("wisland-guide-{}", uuid::Uuid::new_v4()));
        let guide = root.join("docs/PLUGIN_DEV.md");
        let check_example = |text: &str| {
            assert!(text.contains("# Wisland 插件开发指南"));
            assert!(text.contains("wisland_example_counter"));
            assert!(text.contains("fn on_event(state, ev)"));
        };
        open_plugin_guide(&root, |_| panic!("no local guide"), check_example);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(&guide, "local guide").unwrap();
        open_plugin_guide(
            &root,
            |path| {
                assert_eq!(Path::new(path), guide);
                true
            },
            |_| panic!("local guide should take priority"),
        );
        open_plugin_guide(&root, |_| false, check_example);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugins_category_and_deep_search_match_inner_settings() {
        let cfg = Config::default();
        let sample_meta = wisland_sdk::PluginMeta {
            id: "sample",
            name: "饮水打卡".into(),
            glyph: wisland_sdk::Glyphs::BOLT,
            preferred_height: 220.0,
            description: "测试饮水提醒插件".into(),
            version: "0.1.0".into(),
            author: "Test".into(),
            external: true,
        };
        let mut view = SettingsViewState {
            category_idx: SETTINGS_CATEGORIES
                .iter()
                .position(|c| c.0 == "plugins")
                .unwrap(),
            plugins: vec![sample_meta],
            ..Default::default()
        };
        sync(None, &cfg, &mut view);
        assert!(view.rows.iter().any(|r| r.key == "!plugin_toggle:sample"));

        // Deep search matches inner description / option labels across categories.
        view.search = "WARP".into();
        sync(None, &cfg, &mut view);
        assert!(view.rows.iter().any(|r| r.key == "island.renderer"));
        assert!(
            view.matched_categories
                .as_ref()
                .is_some_and(|c| !c.is_empty())
        );

        // Deep search matches plugin name & description.
        view.search = "饮水".into();
        sync(None, &cfg, &mut view);
        assert!(view.rows.iter().any(|r| r.key == "!plugin_toggle:sample"));

        // Deep search matches action button label.
        view.search = "检查更新".into();
        sync(None, &cfg, &mut view);
        assert!(view.rows.iter().any(|r| r.key == "!check_update"));
    }

    #[test]
    fn knowledge_fields_collapse_by_mode_and_accept_plain_directories() {
        let cat_idx = SETTINGS_CATEGORIES
            .iter()
            .position(|c| c.0 == "knowledge")
            .unwrap();
        let keys_for = |cfg: &Config| {
            let mut view = SettingsViewState {
                category_idx: cat_idx,
                knowledge_advanced: true,
                ..Default::default()
            };
            sync(None, cfg, &mut view);
            view.rows.into_iter().map(|r| r.key).collect::<Vec<_>>()
        };

        let mut cfg = Config::default();
        let mut view = SettingsViewState {
            category_idx: cat_idx,
            ..Default::default()
        };
        sync(None, &cfg, &mut view);
        assert!(view.rows.len() <= 7);
        assert!(!view.rows.iter().any(|r| r.key == "knowledge.template"));
        assert!(view.rows.iter().any(|r| r.key == "!knowledge_preview"));
        view.search = "笔记模板".into();
        sync(None, &cfg, &mut view);
        assert!(view.rows.iter().any(|r| r.key == "knowledge.template"));
        let local_keys = keys_for(&cfg);
        assert!(local_keys.contains(&"knowledge.local_archive".to_owned()));
        assert!(!local_keys.contains(&"knowledge.llm_base".to_owned()));
        assert!(!local_keys.contains(&"knowledge.ssh_host".to_owned()));

        cfg.set("knowledge.mode", json!("direct"));
        cfg.set("knowledge.mineru_mode", json!("self_hosted"));
        let direct_keys = keys_for(&cfg);
        assert!(direct_keys.contains(&"!knowledge_llm_preset".to_owned()));
        assert!(direct_keys.contains(&"knowledge.mineru_api_url".to_owned()));
        assert!(!direct_keys.contains(&"knowledge.server_url".to_owned()));

        cfg.set("knowledge.mineru_mode", json!("cloud"));
        let cloud_keys = keys_for(&cfg);
        assert!(!cloud_keys.contains(&"knowledge.mineru_api_url".to_owned()));
        assert!(cloud_keys.contains(&"knowledge.mineru_token".to_owned()));

        let mut legacy_ssh = Config::default();
        knowledge_config::set_field(&mut legacy_ssh, "knowledge.mode", json!("ssh"));
        assert_eq!(knowledge_config::mode(&legacy_ssh), KnowledgeMode::Ssh);
        assert_eq!(legacy_ssh.get_bool("knowledge.ssh_enabled"), Some(true));
        assert!(keys_for(&legacy_ssh).contains(&"knowledge.ssh_host".to_owned()));

        let prev = Config::default();
        let mut plain = prev.clone();
        plain.set("knowledge.vault", json!("."));
        assert!(validate(&plain, &prev).is_ok());
    }
}
