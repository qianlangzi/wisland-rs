use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use wisland_core::config::Config;
use wisland_render::{
    SETTINGS_CATEGORIES, SettingRowView, SettingsViewState, settings_view::SettingControl,
};
use wisland_services::translate::{builtin_platforms, validate_extra_headers};
use wisland_win32::{
    HotkeyManager, IslandWindow, TrayMenuItem, launch_app, parse_hotkey, prompt_secret, prompt_text,
};

use crate::{HOTKEY_CLIPBOARD_ID, HOTKEY_KNOWLEDGE_ID, HOTKEY_TOGGLE_ID, HOTKEY_TRANSLATE_ID};

const HOTKEYS: &[(&str, &str, i32)] = &[
    ("hotkeys.toggle", "展开 / 收起", HOTKEY_TOGGLE_ID),
    ("hotkeys.translate", "翻译剪贴板", HOTKEY_TRANSLATE_ID),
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
        "渲染器（重启生效）",
        Choice(&[
            ("auto", "自动（优先 GPU）"),
            ("warp", "低内存（WARP）"),
            ("software", "兼容（分层窗口）"),
            ("gpu", "GPU 加速"),
        ]),
    ),
    ("island.font_family", "字体", Text),
    ("island.exclude_from_capture", "防截屏", Bool),
    ("island.blur_fps", "背景刷新率（帧/秒）", Integer(2, 30)),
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
        "收起态默认内容",
        Choice(&[
            ("clock", "时间天气"),
            ("pet", "小形象"),
            ("music", "正在播放"),
        ]),
    ),
    ("island.auto_cycle_s", "自动轮换间隔（秒）", Integer(0, 600)),
    ("island.tab_order", "板块顺序（每行一个 ID）", List),
    (
        "island.hidden_tabs",
        "隐藏板块",
        Toggles(&[
            ("stock", "股票"),
            ("weather", "天气"),
            ("ctl", "控制"),
            ("clip", "剪贴板"),
            ("trans", "翻译"),
            ("knowledge", "知识"),
        ]),
    ),
];
const MEDIA: &[Field] = &[
    ("media.auto_show", "开始播放时自动显示", Bool),
    ("media.lyrics", "显示滚动歌词", Bool),
    ("media.netease_log", "网易云播放日志（兼容配置）", Bool),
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
    ("dsh.include_subagents", "提醒子任务（兼容配置）", Bool),
    ("dsh.skip_when_active", "前台时跳过（兼容配置）", Bool),
    ("dsh.body_chars", "正文长度", Integer(40, 240)),
    ("dsh.sessions_dir", "会话目录", Text),
    ("notify.open.qq", "QQ 路径", Text),
    ("notify.open.wechat", "微信路径", Text),
    ("notify.open.mail", "邮件应用路径", Text),
    ("notify.open.feishu", "飞书路径", Text),
    ("notify.open.dingtalk", "钉钉路径", Text),
    ("notify.open.dsh", "DeepSeek 路径", Text),
    (
        "mail.interval_s",
        "IMAP 检查间隔（兼容配置）",
        Integer(30, 3600),
    ),
    ("mail.imap", "IMAP 账户（兼容配置）", Action),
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
const TRANSLATE: &[Field] = &[
    ("translate.target_language", "目标语言", Action),
    ("translate.platform", "平台", Action),
    (
        "translate.region",
        "接口区域",
        Choice(&[("cn", "国内站"), ("global", "国际站")]),
    ),
    ("translate.model", "模型", Action),
    ("translate.api_key", "当前平台 API Key", Action),
];
const CUSTOM: &[Field] = &[
    ("translate.base_url", "接口地址", Text),
    (
        "translate.custom_protocol",
        "接口协议",
        Choice(&[
            ("openai", "OpenAI"),
            ("anthropic", "Anthropic"),
            ("gemini", "Gemini"),
        ]),
    ),
    (
        "translate.custom_auth",
        "Anthropic 鉴权",
        Choice(&[
            ("x-api-key", "x-api-key"),
            ("bearer", "Authorization: Bearer"),
        ]),
    ),
    ("translate.custom_headers", "自定义请求头", Json(false)),
];
const LIVE: &[Field] = &[
    (
        "live.audio.source",
        "采集来源",
        Choice(&[("loopback", "系统声音"), ("mic", "麦克风")]),
    ),
    ("live.audio.device", "设备名", Text),
    ("live.models_dir", "模型目录", Text),
    ("live.vad.threshold", "静音检测阈值", Decimal(0.1, 0.9)),
    (
        "live.vad.min_silence_ms",
        "最短静音（毫秒）",
        Integer(100, 1500),
    ),
    (
        "live.vad.min_speech_ms",
        "最短语音（毫秒）",
        Integer(100, 1000),
    ),
    ("live.asr.partial", "实时识别草稿", Bool),
    (
        "live.asr.draft_interval_ms",
        "草稿刷新间隔（毫秒）",
        Integer(200, 2000),
    ),
    ("live.asr.final_threads", "识别线程数", Integer(1, 16)),
    ("live.asr.max_segment_s", "最长单句（秒）", Integer(3, 30)),
    ("live.asr.context_prompt", "沿用上一句提示", Bool),
    ("live.translate.enabled", "字幕翻译", Bool),
    ("live.translate.live", "边说边译", Bool),
    ("live.translate.context_lines", "上下文行数", Integer(0, 10)),
    ("learn.deck", "Anki 牌组", Text),
    ("learn.ankiconnect_url", "AnkiConnect 地址", Text),
    ("learn.auto_sync", "同步到 Anki", Bool),
    ("learn.screenshot", "保存单词配图", Bool),
    ("learn.player_title", "播放器标题", Text),
    ("learn.source", "单词卡来源", Text),
];
const LAUNCHER: &[Field] = &[
    ("clipboard.max", "剪贴板保留条数", Integer(1, 100)),
    ("launcher", "启动器条目", Action),
];
const KNOWLEDGE: &[Field] = &[
    ("knowledge.vault", "Obsidian 知识库", Text),
    (
        "knowledge.max_upload_mb",
        "采集上限（MiB）",
        Integer(1, 2048),
    ),
    ("knowledge.server_url", "知识 API 地址", Text),
    ("knowledge.token", "访问令牌", Secret),
    ("!knowledge_health", "检查服务器连接", Action),
    ("knowledge.ssh_enabled", "沿用 SSH 隧道", Bool),
    ("knowledge.ssh_host", "SSH 主机", Text),
    ("knowledge.ssh_user", "SSH 用户", Text),
    ("knowledge.ssh_port", "SSH 端口", Integer(1, 65535)),
    ("knowledge.ssh_remote_port", "远端 API 端口", Integer(1, 65535)),
    (
        "knowledge.ssh_local_port",
        "本地转发端口",
        Integer(1, 65535),
    ),
    ("knowledge.ssh_key", "SSH 私钥路径", Text),
    ("knowledge.auto_upload", "自动上传新材料", Bool),
    (
        "knowledge.upload_delay_s",
        "上传延迟（秒）",
        Integer(0, 600),
    ),
    ("knowledge.interview_mode", "面试模式", Bool),
    ("knowledge.organizer_enabled", "自动关联与索引", Bool),
];
const SYSTEM: &[Field] = &[
    ("clash.config_dir", "Clash Verge 配置目录", Text),
    (
        "clash.proxy_port",
        "代理端口（兼容配置）",
        Integer(1, 65535),
    ),
    ("clash.app", "Clash Verge 程序", Text),
    ("brightness.twinkle", "Twinkle 路径（兼容配置）", Text),
];
const ADVANCED: &[Field] = &[
    ("!open", "打开配置文件", Action),
    ("!folder", "显示配置所在文件夹", Action),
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

    fn modified(&self) -> bool {
        self.config != self.baseline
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
        "translate" => {
            let mut rows = TRANSLATE.to_vec();
            if config.get_bool("translate.custom_enabled") == Some(true) {
                rows.extend_from_slice(CUSTOM);
            }
            rows
        }
        "live" => LIVE.to_vec(),
        "launcher" => LAUNCHER.to_vec(),
        "knowledge" => KNOWLEDGE.to_vec(),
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

pub fn inline_text(key: &str, view: &SettingsViewState, draft: &Draft) -> Option<String> {
    let (_, _, input) = fields(category(view.category_idx), &draft.config)
        .into_iter()
        .find(|(field, _, _)| *field == key)?;
    if !matches!(input, Text | Integer(..) | Decimal(..)) || key == "island.font_family" {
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
    let (_, _, input) = fields(category(view.category_idx), &draft.config)
        .into_iter()
        .find(|(field, _, _)| *field == key)
        .ok_or("设置项已不可用")?;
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
        draft.config.set(key, entry);
        if key == "weather.city" {
            draft.config.set("weather.lat", Value::Null);
            draft.config.set("weather.lon", Value::Null);
        }
    }
    Ok(())
}

pub fn sync(draft: Option<&Draft>, live: &Config, view: &mut SettingsViewState) {
    let cfg = draft.map_or(live, |draft| &draft.config);
    let selected = category(view.category_idx);
    view.modified = draft.is_some_and(Draft::modified);
    if selected == "about" {
        view.rows = vec![
            row("", "版本", view.version_label.clone(), false),
            row("", "当前渲染器", view.gpu_label.clone(), false),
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
        ];
        return;
    }
    let mut group = "";
    view.rows = fields(selected, cfg)
        .into_iter()
        .map(|(key, label, input)| {
            if let Some(title) = section_heading(key) {
                group = title;
            }
            let value = value_text(cfg, key, input);
            let mut item = row(key, label, value, true);
            item.group = group;
            item.description = description(key);
            item.control = match input {
                Bool => SettingControl::Toggle(cfg.get_bool(key).unwrap_or(false)),
                Choice(_) | Toggles(_) | List | Json(_) => SettingControl::Select,
                Action if !key.starts_with('!') && key != "translate.api_key" => {
                    SettingControl::Select
                }
                Action => SettingControl::Action,
                _ => SettingControl::Text,
            };
            item
        })
        .collect();
    if selected == "live" {
        view.rows.insert(
            0,
            row("", "字幕与 Anki 参数", "供整合版兼容使用".into(), false),
        );
    }
}

fn section_heading(key: &str) -> Option<&'static str> {
    Some(match key {
        "island.edge" => "位置与屏幕",
        "island.theme" => "主题与效果",
        "island.expand_mode" => "展开与收起",
        "island.compact_view" => "收起态",
        "island.tab_order" => "板块",
        "hotkeys.toggle" => "快捷键",
        "media.auto_show" => "播放",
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
        "translate.target_language" => "文本翻译",
        "translate.platform" => "平台与模型",
        "translate.base_url" => "自定义接口",
        "live.audio.source" => "声音来源",
        "live.models_dir" => "日语识别",
        "live.translate.enabled" => "字幕翻译",
        "learn.deck" => "单词本与 Anki",
        "clipboard.max" => "剪贴板",
        "launcher" => "启动器",
        "knowledge.vault" => "本地知识库",
        "knowledge.server_url" => "服务器连接",
        "knowledge.auto_upload" => "上传与整理",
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
            "所有模式均按原生分辨率绘制。自动模式优先 GPU 加速，低内存模式在高分屏上可能掉帧。"
        }
        "island.font_family" => "可选常用字体，也可以填写已安装的字体名称。",
        "island.blur_fps" => "背景变化的采样频率。",
        "island.expand_mode" => "悬停展开、常驻展开或保持收起。",
        "island.hover_expand" => "关闭后可以单击胶囊展开。",
        "island.compact_view" => "滚轮可以在时间天气、小形象和音乐之间切换。",
        "island.auto_cycle_s" => "时间天气与小形象的自动轮换间隔，0 表示停用。",
        "island.hidden_tabs" => "主页与消息保留显示，其他页签可隐藏。",
        "media.auto_show" => "开始播放时让音乐视图自动出现在收起态。",
        "media.lyrics_sources" => "按先后顺序尝试歌词源，可用 kugou、netease、lrclib 和 custom。",
        "media.priority" => "播放器同时播放时，优先显示列表里靠前的播放器。",
        "notify.modules" => "选择消息页显示的来源。",
        "notify.body_preview" => "选择可以在提醒中显示正文的来源。",
        "notify.popup.position" => "桌面弹窗从指定位置向内堆叠。",
        "stocks.watchlist" => "支持沪深京 A 股、港股及美股代码，每行一项。",
        "stocks.research.api_url" => "留空时由本机计算行情和分时指标。填写 TradingAgents HTTP 基址可获取多智能体研报。",
        "stocks.pct_alert" => "当天涨跌幅达到设定值时提醒，0 表示关闭。",
        "weather.api_key" => "留空使用无需密钥的 Open-Meteo。",
        "weather.city" => "自动定位失败时使用的默认城市。",
        "weather.cities" => "可增删城市，也可选填纬度、经度。",
        "weather.pinned_city" => "绑定后，收起态持续显示这座城市的天气。",
        "translate.platform" => "选择内置平台、自定义接口或沿用旧配置。",
        "translate.model" => "使用平台预设，或手动输入模型 ID。",
        "translate.api_key" => "只显示配置状态，密钥保存在本机配置。",
        "clipboard.max" => "置顶记录不计入保留条数。",
        "launcher" => "添加应用、快捷方式或文件到主页启动器。",
        "knowledge.vault" => "选择包含 .obsidian 的仓库根目录。",
        "knowledge.server_url" => "本机可填 http://127.0.0.1:18768，云端请用 HTTPS。直连时关闭 SSH。",
        "knowledge.ssh_enabled" => "没有域名时可开启，使用 SSH 转发 API，忽略直连地址。",
        "knowledge.ssh_remote_port" => "远端回环地址的端口。原服务 8766，Rust 并行部署 8767。",
        "knowledge.interview_mode" => "打开后新材料按面试题拆分。日常资料收集请关闭。",
        "knowledge.organizer_enabled" => "新笔记按共同主题关联，导航写入 10 Knowledge Hub/Wisland 索引.md。",
        "knowledge.auto_upload" => "新材料先保存在本机，随后按上传延迟入队。",
        "!knowledge_health" => "使用当前表单的地址和令牌检查服务状态。",
        "!import" => "导入的内容先进入草稿，点保存后生效。",
        "!export" => "将当前草稿导出到本机的新配置文件。",
        "!reset" => "使用出厂预设替换草稿，保存后应用。",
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
        (_, Secret) | ("translate.api_key", _) => {
            let key = if key == "translate.api_key" {
                secret_key(config)
            } else {
                key.into()
            };
            let value = config.get_str(&key);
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
        ("translate.platform", _) => {
            if config.get_bool("translate.custom_enabled") == Some(true) {
                "自定义接口".into()
            } else {
                builtin_platforms()
                    .iter()
                    .find(|p| Some(p.id) == raw.as_str())
                    .map_or_else(
                        || {
                            raw.as_str()
                                .filter(|v| !v.is_empty())
                                .unwrap_or("沿用旧配置")
                                .into()
                        },
                        |p| p.name.into(),
                    )
            }
        }
        ("translate.model", _) => config
            .get_str(model_key(config))
            .filter(|v| !v.is_empty())
            .or_else(|| {
                builtin_platforms()
                    .iter()
                    .find(|p| config.get_str("translate.platform") == Some(p.id))
                    .map(|p| p.default_model)
            })
            .unwrap_or("默认")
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
        (_, Action) if key.starts_with('!') => "打开".into(),
        _ => raw
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or("未设置")
            .into(),
    }
}

fn use_platform(config: &Config) -> bool {
    config.get_bool("translate.custom_enabled") != Some(true)
        && config
            .get_str("translate.platform")
            .is_some_and(|platform| !platform.is_empty())
}

fn model_key(config: &Config) -> &'static str {
    if use_platform(config) {
        "translate.platform_model"
    } else {
        "translate.model"
    }
}

fn secret_key(config: &Config) -> String {
    if use_platform(config) {
        format!(
            "translate.keys.{}",
            config.get_str("translate.platform").unwrap_or_default()
        )
    } else {
        "translate.api_key".into()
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

pub fn edit(
    key: &str,
    view: &SettingsViewState,
    draft: &mut Draft,
    path: &Path,
    owner: &IslandWindow,
) -> Result<(), String> {
    let cfg = &mut draft.config;
    match key {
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
            let options = [
                "默认字体",
                "HarmonyOS Sans",
                "MiSans",
                "Microsoft YaHei UI",
                "Segoe UI",
                "手动填写",
            ];
            if let Some(index) = choose(owner, &options.map(str::to_owned)) {
                let value = match index {
                    0 => Some(String::new()),
                    5 => prompt_text(
                        owner.hwnd(),
                        "本机字体名称",
                        cfg.get_str(key).unwrap_or_default(),
                        false,
                    ),
                    _ => Some(options[index].into()),
                };
                if let Some(value) = value {
                    cfg.set(key, json!(value.trim()));
                }
            }
        }
        "weather.cities" => crate::weather_ui::edit_cities(owner, cfg)?,
        "weather.pinned_city" => crate::weather_ui::choose_pin(owner, cfg),
        "mail.imap" => edit_mail(owner, cfg)?,
        "launcher" => edit_launcher(owner, cfg)?,
        "translate.platform" => {
            let mut choices = vec!["沿用旧配置".into(), "自定义接口".into()];
            choices.extend(builtin_platforms().iter().map(|p| p.name.into()));
            if let Some(index) = choose(owner, &choices) {
                cfg.set("translate.custom_enabled", json!(index == 1));
                if index != 1 {
                    let platform = if index == 0 {
                        ""
                    } else {
                        builtin_platforms()[index - 2].id
                    };
                    if cfg.get_str("translate.platform") != Some(platform) {
                        cfg.set("translate.platform", json!(platform));
                        cfg.set("translate.platform_model", json!(""));
                    }
                }
            }
        }
        "translate.model" => {
            let choices = model_choices(cfg);
            if let Some(index) = choose(owner, &choices) {
                let key = model_key(cfg);
                let value = if index == 0 {
                    prompt_text(
                        owner.hwnd(),
                        "模型 ID",
                        cfg.get_str(key).unwrap_or_default(),
                        false,
                    )
                } else {
                    Some(choices[index].clone())
                };
                if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                    cfg.set(key, json!(value.trim()));
                }
            }
        }
        "translate.target_language" => {
            let choices = [
                "简体中文",
                "繁体中文",
                "英语",
                "日语",
                "韩语",
                "法语",
                "德语",
                "西班牙语",
                "手动输入",
            ]
            .map(str::to_owned);
            if let Some(index) = choose(owner, &choices) {
                let value = if index == choices.len() - 1 {
                    prompt_text(
                        owner.hwnd(),
                        "目标语言",
                        cfg.get_str(key).unwrap_or_default(),
                        false,
                    )
                } else {
                    Some(choices[index].clone())
                };
                if let Some(value) = value {
                    cfg.set(key, json!(value.trim()));
                }
            }
        }
        "translate.api_key" => {
            if let Some(key) = prompt_secret(owner.hwnd(), "当前接口的 API Key，留空清除")
            {
                cfg.set(&secret_key(cfg), json!(key.trim()));
            }
        }
        _ => {
            let Some((_, label, input)) = fields(category(view.category_idx), cfg)
                .into_iter()
                .find(|&(field, _, _)| field == key)
            else {
                return Ok(());
            };
            if let Some(value) = field_value(owner, cfg, key, label, input)? {
                cfg.set(key, value);
                if key == "island.expand_mode" {
                    cfg.set("island.pinned", json!(cfg.get_str(key) == Some("always")));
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

fn model_choices(config: &Config) -> Vec<String> {
    let mut labels = vec!["手动填写模型 ID".into()];
    if use_platform(config) {
        let models: &[&str] = match config.get_str("translate.platform").unwrap_or_default() {
            "deepseek" => &["deepseek-flash", "deepseek-v4-pro"],
            "kimi" => &[
                "kimi-for-coding",
                "k3-256k",
                "k3",
                "k3.1-pro",
                "k3.1-pro-highspeed",
                "kimi-for-coding-highspeed",
            ],
            "moonshot" => &["kimi-k3", "kimi-k2.5"],
            "minimax" => &["MiniMax-M3.1-Flash", "MiniMax-M3"],
            "alibaba" => &["qwen3.8-flash", "qwen3.8-max"],
            "gemini" => &["gemini-3.8-flash"],
            "grok" => &["grok-4.7"],
            "doubao" => &["doubao-seed-2-1-pro-260915", "doubao-seed-2-0-lite-260428"],
            "opencodego" => &["glm-5.3-flash", "glm-5.3", "kimi-k3"],
            _ => &[],
        };
        labels.extend(models.iter().map(|model| (*model).into()));
    }
    labels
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
            Ok(
                prompt_text(owner.hwnd(), &format!("{label}，每行一项"), &initial, true).map(
                    |value| {
                        let mut seen = BTreeSet::new();
                        json!(
                            value
                                .lines()
                                .map(str::trim)
                                .filter(|line| !line.is_empty() && seen.insert(*line))
                                .collect::<Vec<_>>()
                        )
                    },
                ),
            )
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
        Secret => Ok(prompt_secret(owner.hwnd(), &format!("{label}，留空清除"))
            .map(|value| json!(value.trim()))),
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
    if &next == config {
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
            next.save(path)
                .map_err(|error| format!("设置保存失败：{error}"))
        };
        let connects = |config: &Config| {
            config
                .get_str("knowledge.token")
                .is_some_and(|token| !token.trim().is_empty())
                && (config.get_bool("knowledge.ssh_enabled") == Some(true)
                    || config
                        .get_str("knowledge.server_url")
                        .is_some_and(|value| !value.trim().is_empty()))
        };
        if connects(&next)
            && (!connects(config)
                || crate::knowledge_capture::endpoint(config) != crate::knowledge_capture::endpoint(&next)
                || config.get("knowledge.ssh_enabled") != next.get("knowledge.ssh_enabled")
                || (next.get_bool("knowledge.ssh_enabled") == Some(true)
                    && ["knowledge.ssh_remote_port", "knowledge.ssh_host", "knowledge.ssh_port"]
                        .iter().any(|key| config.get(key) != next.get(key))))
            && let Some(store) = knowledge
        {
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
        if let Some(url) = config
            .get_str("knowledge.server_url")
            .filter(|v| !v.trim().is_empty())
        {
            wisland_knowledge::client::validate_server_url(url)
                .map_err(|error| error.to_string())?;
        }
        if let Some(vault) = config
            .get_str("knowledge.vault")
            .filter(|v| !v.trim().is_empty())
            && !PathBuf::from(wisland_win32::expand_env_vars(vault))
                .join(".obsidian")
                .is_dir()
        {
            return Err("请选择包含 .obsidian 的仓库目录".into());
        }
    }
    if config.get("translate.custom_headers") != previous.get("translate.custom_headers") {
        let headers = serde_json::from_value(
            config
                .get("translate.custom_headers")
                .cloned()
                .unwrap_or(json!({})),
        )
        .map_err(|_| "请求头需要文本键和值")?;
        validate_extra_headers(&headers).map_err(|error| error.to_string())?;
    }
    if config.get("translate.base_url") != previous.get("translate.base_url")
        && config.get_bool("translate.custom_enabled") == Some(true)
    {
        let url = reqwest::Url::parse(config.get_str("translate.base_url").unwrap_or_default())
            .map_err(|_| "自定义接口地址格式无效")?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err("请输入有效的 HTTP 或 HTTPS 地址".into());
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(count(NOTIFY, "notify.popup.position"), Some(6));
        for preset in builtin_platforms() {
            let mut cfg = cfg.clone();
            cfg.set("translate.platform", json!(preset.id));
            assert!(
                model_choices(&cfg)
                    .iter()
                    .any(|model| model == preset.default_model),
                "{}",
                preset.id
            );
        }
    }

    #[test]
    fn draft_keeps_live_changes_in_other_fields_and_rejects_conflicting_hotkeys() {
        let original = Config::default();
        let mut draft = Draft::new(&original);
        draft.config.set("island.theme", json!("sky"));
        draft
            .config
            .set("translate.keys.kimi", json!("local-test-secret"));
        let mut active = original.clone();
        active.set("island.pos", json!(0.9));
        active.set("stocks.fund_code", json!("000001"));
        let result = draft.candidate(&active);
        assert_eq!(result.get_f64("island.pos"), Some(0.9));
        assert_eq!(result.get_str("stocks.fund_code"), Some("000001"));
        assert_eq!(result.get_str("island.theme"), Some("sky"));
        assert_ne!(result, draft.config);
        draft.config.set("hotkeys.translate", json!("ctrl+ALT+i"));
        assert!(validate(&draft.config, &original).is_err());
    }
}
