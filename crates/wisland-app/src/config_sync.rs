use crate::frame_loop::AppState;
use crate::home_state;
use crate::input::page_content_height;
use crate::knowledge_capture::sync_queue;
use crate::knowledge_config::{self, KnowledgeMode};
use crate::notifications;
use crate::placement::Placement;
use crate::settings_input;
use crate::settings_panel::{PanelAction, SettingsPanel};
use crate::translation;
use crate::weather_ui;
use crate::workers::{AsyncMsg, ControlCommand, MediaCommand, spawn_notifications};
use chrono::Local;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tracing::warn;
use wisland_core::config::Config;
use wisland_core::shape::{Edge, RectF};
use wisland_core::state::{BREATH_BAND, EXP_W, IslandGeometry, PAD};
use wisland_knowledge::{KnowledgeStore, TaskState};
use wisland_render::{
    CardTone, ClipboardCardView, CompactRenderState, ExpandedRenderState, HomeLayout,
    KnowledgeCardView, LiquidGlassRenderer, PageKey,
};
use wisland_win32::tray::{
    CMD_AUTOSTART, CMD_CHECK_UPDATE, CMD_EXIT, CMD_OPEN_LOGS, CMD_SETTINGS, CMD_THEME_AUTO,
    CMD_THEME_DARK, CMD_THEME_LIGHT, CMD_THEME_ROUGE, CMD_THEME_SKY, CMD_TOGGLE_EXPAND,
    CMD_TOGGLE_PASSTHROUGH,
};
use wisland_win32::{
    ClipboardStore, DirectCompositionHost, IslandWindow, ToastApp, TrayMenuItem, expand_env_vars,
    open_or_focus_app,
};

pub(crate) fn secondary_surface(
    renderer: &LiquidGlassRenderer,
    window: &IslandWindow,
) -> Result<(LiquidGlassRenderer, Option<DirectCompositionHost>), Box<dyn std::error::Error>> {
    let (width, height) = window.physical_size();
    if renderer.is_layered() {
        return Ok((renderer.layered_popup(window.hwnd(), width, height)?, None));
    }
    let host = DirectCompositionHost::new(window.hwnd())?;
    let surface = unsafe { renderer.popup_surface(host.visual_ptr(), width, height)? };
    host.commit()?;
    Ok((surface, Some(host)))
}

pub(crate) fn sync_clipboard_views(
    store: &ClipboardStore,
    clip_path: &std::path::Path,
    expanded: &mut ExpandedRenderState,
) {
    let query = expanded.clipboard_query.trim().to_lowercase();
    let mut items: Vec<_> = store
        .items()
        .iter()
        .filter(|item| {
            query.is_empty() || (item.kind != "image" && item.text.to_lowercase().contains(&query))
        })
        .collect();
    items.sort_by_key(|item| !item.pinned);
    expanded.clipboard_cards = items
        .into_iter()
        .map(|item| {
            let is_image = item.kind == "image";
            let resolved_image = if is_image {
                let orig = std::path::Path::new(&item.image_path);
                let local = clip_path
                    .parent()
                    .zip(orig.file_name())
                    .map(|(p, name)| p.join("clips").join(name))
                    .filter(|p| p.is_file());
                local
                    .as_deref()
                    .unwrap_or(orig)
                    .to_string_lossy()
                    .into_owned()
            } else {
                String::new()
            };
            let preview = if is_image {
                String::new()
            } else {
                item.text
                    .split_whitespace()
                    .flat_map(|word| std::iter::once(' ').chain(word.chars()))
                    .skip(1)
                    .take(400)
                    .collect()
            };
            let time_label = chrono::DateTime::from_timestamp(item.time as i64, 0)
                .map(|dt| dt.with_timezone(&Local).format("%H:%M").to_string())
                .unwrap_or_default();
            ClipboardCardView {
                id: item.id.clone(),
                preview,
                is_image,
                image_path: resolved_image,
                pinned: item.pinned,
                time_label,
            }
        })
        .collect();
}

pub(crate) fn sync_knowledge_views(store: &KnowledgeStore, expanded: &mut ExpandedRenderState) {
    let kind_filter = match expanded.knowledge_filter.as_str() {
        "图片" => Some("image"),
        "文档" => Some("document"),
        "文字" => Some("text"),
        "音频" => Some("audio"),
        "视频" => Some("video"),
        _ => None,
    };
    let removed = expanded.knowledge_filter == "回收站";
    let page = match store.card_list(&expanded.knowledge_query, kind_filter, removed, 60) {
        Ok(tasks) => tasks,
        Err(error) => {
            warn!(%error, "could not query knowledge cards");
            return;
        }
    };
    expanded.knowledge_offset = page.offset;
    expanded.knowledge_total = page.total;
    expanded.knowledge_cards = page
        .cards
        .into_iter()
        .map(|t| {
            let state = t.state;
            let tone = match state {
                TaskState::Done => CardTone::Success,
                TaskState::Remote | TaskState::LocalProcessing | TaskState::Received => {
                    CardTone::Accent
                }
                TaskState::Failed | TaskState::Conflict => CardTone::Danger,
                _ => CardTone::Neutral,
            };
            let preview_src = if !t.error.is_empty() {
                &t.error
            } else {
                &t.preview
            };
            let mut tags = t.user_tags;
            for tag in t.ai_tags.into_iter().take(5) {
                if !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
            KnowledgeCardView {
                id: t.id,
                image_path: (t.kind == "image").then(|| t.path.to_string_lossy().into_owned()),
                title: if let Some(title) = t.title.filter(|s| !s.trim().is_empty()) {
                    title
                } else if t.kind == "image"
                    && t.name
                        .split('.')
                        .next()
                        .is_some_and(|s| s.len() >= 24 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    "图片素材".into()
                } else if t.name.is_empty() {
                    "未命名材料".into()
                } else {
                    t.name
                },
                preview: preview_src.chars().take(140).collect(),
                kind_label: if t.kind == "image" {
                    "图片".into()
                } else {
                    t.kind
                },
                state_label: if removed {
                    "右键恢复"
                } else if t.disposition == "local" && t.cancel_pending {
                    "待云端取消"
                } else if t.disposition == "local" {
                    "已保存在本机"
                } else if t.needs_filing && matches!(state, TaskState::Done | TaskState::SourceOnly)
                {
                    "待分类"
                } else if state == TaskState::Queued {
                    "待处理"
                } else {
                    state.label()
                }
                .into(),
                state_tone: tone,
                tags,
            }
        })
        .collect();
}

pub(crate) fn sync_knowledge_hint(config: &Config, expanded: &mut ExpandedRenderState) {
    let vault = knowledge_config::vault_dir(config);
    let vault_ok = vault.as_deref().is_some_and(|p| p.is_dir());
    expanded.knowledge_is_obsidian = vault
        .as_deref()
        .is_some_and(wisland_knowledge::is_obsidian_vault);
    let mode = knowledge_config::mode(config);
    let local_archive = config.get_bool("knowledge.local_archive").unwrap_or(true);
    // Deliberately choosing capture-only is a complete setup.
    let hint = if mode == KnowledgeMode::Local && !local_archive {
        expanded.knowledge_banner = None;
        return;
    } else if !vault_ok {
        match mode {
            KnowledgeMode::Local => "未选输出目录 · 材料暂存在本机，点此选择 Obsidian 或普通文件夹",
            _ => "尚未选择输出目录（支持 Obsidian 或任意文件夹），点击完成配置",
        }
    } else if mode == KnowledgeMode::Direct && knowledge_config::build_llm_model(config).is_err() {
        "请检查模型地址、名称、密钥及 MinerU 配置"
    } else if matches!(mode, KnowledgeMode::Server | KnowledgeMode::Ssh)
        && (knowledge_config::endpoint(config).is_empty()
            || config
                .get_str("knowledge.token")
                .unwrap_or_default()
                .trim()
                .is_empty())
    {
        "远程知识服务尚未填写地址或访问令牌"
    } else {
        expanded.knowledge_banner = None;
        return;
    };
    expanded.knowledge_banner = Some((hint.to_owned(), "去设置".to_owned()));
}

async fn check_knowledge_health(config: &Config) -> String {
    let vault = knowledge_config::vault_dir(config);
    let vault_status = match vault.as_deref() {
        Some(path) if wisland_knowledge::is_obsidian_vault(path) => "Obsidian 仓库",
        Some(path) if path.is_dir() => "普通 Markdown 文件夹",
        Some(_) => "输出目录不存在",
        None => "未选择输出目录",
    };
    match knowledge_config::mode(config) {
        KnowledgeMode::Local => {
            let archive = if config.get_bool("knowledge.local_archive").unwrap_or(true) {
                "自动本地归档"
            } else {
                "仅本机暂存"
            };
            format!("仅本地收集 · {archive} · {vault_status}")
        }
        KnowledgeMode::Direct => match knowledge_config::build_llm_model(config) {
            Ok(model) => match model.check_connection().await {
                Ok(msg) => format!("{msg} · {vault_status}"),
                Err(err) => err,
            },
            Err(err) => err,
        },
        mode => {
            let address = knowledge_config::endpoint(config);
            let token = config.get_str("knowledge.token").unwrap_or_default().trim();
            if address.is_empty() || token.is_empty() {
                return "请填写服务器地址和访问令牌".into();
            }
            let Ok(client) = wisland_knowledge::client::KnowledgeHttpClient::new(&address, token)
            else {
                return "服务器地址无效".into();
            };
            match tokio::time::timeout(Duration::from_secs(10), client.health()).await {
                Ok(Ok(health)) if matches!(health.api_version, 3 | 4) => {
                    let label = if mode == KnowledgeMode::Ssh {
                        "SSH"
                    } else {
                        "直连"
                    };
                    let mineru = if health.mineru_enabled {
                        " · MinerU 已启用"
                    } else {
                        ""
                    };
                    format!(
                        "{label} · API v{}{mineru} · {vault_status}",
                        health.api_version
                    )
                }
                Ok(Ok(_)) => "服务版本不匹配".into(),
                _ => "连接失败，请检查地址、令牌和 SSH 隧道".into(),
            }
        }
    }
}

pub(crate) fn use_composition_default(config: &Config) -> bool {
    std::env::args().any(|arg| arg == "--gpu")
        || config.get_str("island.renderer").unwrap_or("auto") != "software"
}

pub(crate) fn viewport_size(edge: Edge, scale: f32, large: bool) -> (f32, f32) {
    // Fixed margins cover the shadow and both edge fillets, even at half scale.
    // Leave space for the overshoot of a spring opening from the mini state.
    if large {
        ((EXP_W + 66.) * scale + 56., (400. + 60.) * scale + 110.)
    } else if edge.is_horizontal() {
        // The origin along the edge stays fixed while opening and closing.
        ((EXP_W + 66.) * scale + 56., (86. * scale + 32.).max(128.))
    } else {
        ((100. * scale + 36.).max(128.), (400. + 60.) * scale + 110.)
    }
}

pub(crate) fn save_tab_order(
    config: &mut Config,
    config_path: &std::path::Path,
    visible: &[PageKey],
) {
    let mut order: Vec<serde_json::Value> = visible
        .iter()
        .map(|p| serde_json::Value::String(p.as_str().to_owned()))
        .collect();
    for existing in extract_string_list(config, "island.tab_order") {
        if !visible.iter().any(|p| p.as_str() == existing) {
            order.push(serde_json::Value::String(existing));
        }
    }
    config.set("island.tab_order", serde_json::Value::Array(order));
    let _ = config.save(config_path);
}

pub(crate) fn sync_tabs(config: &Config, expanded: &mut ExpandedRenderState) {
    let hidden = extract_string_list(config, "island.hidden_tabs");
    let order = extract_string_list(config, "island.tab_order");
    let mut all_pages: Vec<PageKey> = PageKey::ALL.to_vec();
    for info in &expanded.plugin_tabs {
        all_pages.push(PageKey::Plugin(info.id));
    }
    let mut result = Vec::new();
    for page in order
        .iter()
        .filter_map(|key| all_pages.iter().copied().find(|page| page.as_str() == key))
        .chain(all_pages.iter().copied())
    {
        if !result.contains(&page)
            && (matches!(page, PageKey::Home | PageKey::Messages)
                || !hidden.iter().any(|key| key == page.as_str()))
        {
            result.push(page);
        }
    }
    expanded.visible_tabs = result;
    if !expanded.visible_tabs.contains(&expanded.active_tab) {
        expanded.active_tab = PageKey::Home;
    }
}

pub(crate) fn sync_message_modules(
    config: &Config,
    expanded: &mut ExpandedRenderState,
    compact: &mut CompactRenderState,
    module_ids: &mut Vec<String>,
    previews: &mut Vec<String>,
) {
    *previews = extract_string_list(config, "notify.body_preview");
    *module_ids = extract_string_list(config, "notify.modules");
    if config.get_bool("dsh.enabled") == Some(false) {
        module_ids.retain(|kind| kind != "dsh");
    }
    let old = std::mem::take(&mut expanded.m4.msg_counts);
    expanded.m4.msg_counts = settings_input::MESSAGE_MODULES
        .iter()
        .filter(|(key, _)| module_ids.iter().any(|kind| kind == key))
        .map(|&(key, label)| {
            (
                key.into(),
                label.into(),
                old.iter()
                    .find(|(kind, _, _)| kind == key)
                    .map_or(0, |(_, _, count)| *count),
            )
        })
        .collect();
    expanded.msg_badge_count = expanded
        .m4
        .msg_counts
        .iter()
        .map(|(_, _, count)| count)
        .sum();
    compact.badges.retain(|kind| module_ids.contains(kind));
}

pub(crate) fn extract_string_list(config: &Config, path: &str) -> Vec<String> {
    config
        .get(path)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn clear_unread_kind(
    expanded: &mut ExpandedRenderState,
    compact: &mut CompactRenderState,
    kind: &str,
) -> bool {
    let mut cleared = false;
    if let Some((_, _, count)) = expanded
        .m4
        .msg_counts
        .iter_mut()
        .find(|(key, _, _)| key == kind)
        && *count > 0
    {
        *count = 0;
        cleared = true;
    }
    let before = compact.badges.len();
    compact.badges.retain(|key| key != kind);
    cleared |= compact.badges.len() != before;
    let before_history = expanded.m4.msg_history.len();
    expanded.m4.msg_history.retain(|row| row.kind != kind);
    cleared |= expanded.m4.msg_history.len() != before_history;
    expanded.msg_badge_count = expanded
        .m4
        .msg_counts
        .iter()
        .map(|(_, _, count)| count)
        .sum();
    cleared
}

pub(crate) fn activation_task(
    config: &Config,
    kind: &str,
) -> impl FnOnce() -> bool + Send + 'static {
    // A worker receives only the launch settings, never the notification text.
    let configured = config
        .get_str(&format!("notify.open.{kind}"))
        .unwrap_or_default();
    let candidates: &[&str] = match kind {
        "qq" => &["qq.exe"],
        "wechat" => &["weixin.exe", "wechat.exe"],
        "mail" => &["thunderbird.exe", "olk.exe", "outlook.exe", "hxoutlook.exe"],
        "feishu" => &["feishu.exe", "lark.exe"],
        "dingtalk" => &["dingtalk.exe"],
        "dsh" => &["deepseek.exe"],
        _ => &[],
    };
    let mut hotkey: Option<String> = None;
    if let Some(map) = config
        .get("apps.restore_hotkey")
        .and_then(|v| v.as_object())
    {
        for exe in candidates {
            if let Some(hk) = map.get(*exe).and_then(|v| v.as_str())
                && !hk.trim().is_empty()
            {
                hotkey = Some(hk.to_owned());
                break;
            }
        }
    }
    if hotkey.is_none() {
        hotkey = match kind {
            "wechat" => Some("Ctrl+Alt+W".into()),
            "qq" => Some("Ctrl+Alt+Z".into()),
            _ => None,
        };
    }
    let configured = configured.to_owned();
    move || open_or_focus_app(&configured, candidates, hotkey.as_deref())
}

pub(crate) fn extract_flash_processes(config: &Config) -> BTreeMap<String, ToastApp> {
    let mut out = BTreeMap::new();
    for (exe, kind, name) in [
        ("qq.exe", "qq", "QQ"),
        ("weixin.exe", "wechat", "微信"),
        ("wechat.exe", "wechat", "微信"),
        ("thunderbird.exe", "mail", "邮件"),
        ("hxoutlook.exe", "mail", "邮件"),
        ("olk.exe", "mail", "邮件"),
        ("outlook.exe", "mail", "邮件"),
        ("feishu.exe", "feishu", "飞书"),
        ("lark.exe", "feishu", "飞书"),
        ("dingtalk.exe", "dingtalk", "钉钉"),
    ] {
        out.insert(
            exe.to_owned(),
            ToastApp {
                kind: kind.to_owned(),
                name: name.to_owned(),
            },
        );
    }
    if let Some(map) = config
        .get("notify.flash_processes")
        .and_then(|v| v.as_object())
    {
        for (exe, val) in map {
            let kind = val
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("other")
                .to_owned();
            let name = val
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(exe)
                .to_owned();
            out.insert(exe.to_ascii_lowercase(), ToastApp { kind, name });
        }
    }
    out
}

pub(crate) fn extract_toast_apps(config: &Config) -> BTreeMap<String, ToastApp> {
    let mut out = BTreeMap::new();
    if let Some(map) = config.get("notify.toast_apps").and_then(|v| v.as_object()) {
        for (app_id, val) in map {
            let kind = val
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("other")
                .to_owned();
            let name = val
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(app_id)
                .to_owned();
            out.insert(app_id.clone(), ToastApp { name, kind });
        }
    }
    out
}

// Target a whole number of display refreshes per interaction frame. For
// example 165 Hz uses two refreshes, while 120 Hz uses one. Idle stays separate.
pub(crate) fn animation_period(refresh_hz: u32) -> Duration {
    let hz = if (24..=1000).contains(&refresh_hz) {
        refresh_hz
    } else {
        60
    };
    Duration::from_secs_f64(f64::from(hz.div_ceil(120)) / f64::from(hz))
}

#[cfg(test)]
pub(crate) fn glint_region(body: RectF, edge: Edge, mini: bool) -> RectF {
    let mut r = RectF {
        x: body.x - 18.,
        y: body.y - 18.,
        w: body.w + 36.,
        h: body.h + 36.,
    };
    if !mini {
        match edge {
            Edge::Top => {
                r.y = body.y + body.h - 14.;
                r.h = 28.;
            }
            Edge::Bottom => {
                r.y = body.y - 14.;
                r.h = 28.;
            }
            Edge::Left => {
                r.x = body.x + body.w - 14.;
                r.w = 28.;
            }
            Edge::Right => {
                r.x = body.x - 14.;
                r.w = 28.;
            }
        }
    }
    r
}

#[derive(Default)]
pub(crate) enum InputRegion {
    #[default]
    Unrestricted,
    Bounded(RectF, f32),
}

impl InputRegion {
    fn needs_update(&self, bounds: RectF, dpi: f32, animating: bool) -> bool {
        // Equal logical bounds can map to a different physical window region.
        match self {
            Self::Bounded(old, scale) => {
                *scale != dpi || needs_region_update(*old, bounds, animating)
            }
            Self::Unrestricted => true,
        }
    }

    pub(crate) fn sync(
        &mut self,
        window: &IslandWindow,
        geom: &IslandGeometry,
        paths: &wisland_core::state::IslandPaths,
        layered: bool,
        animating: bool,
    ) {
        // Never clip the window with a 1-bit polygon SetWindowRgn: Win32 clips
        // the rendered surface to the HRGN without anti-aliasing, slicing off
        // smooth Direct2D edges, rim strokes, and outer shadows. Keep a 20 DIP
        // padded rectangle here and route transparent-margin clicks via dynamic
        // WS_EX_TRANSPARENT in frame_render.
        if !layered && geom.mode == wisland_core::state::IslandMode::Anchored {
            let bounds = paths.bounds(body_bounds(geom));
            let dpi = window.dpi_scale();
            if self.needs_update(bounds, dpi, animating) {
                window.set_input_region(bounds);
                *self = Self::Bounded(bounds, dpi);
            }
            return;
        }
        if !matches!(self, Self::Unrestricted) {
            window.clear_input_region();
            *self = Self::Unrestricted;
        }
    }
}

#[test]
fn native_region_uses_padded_bounds_to_preserve_antialiasing() {
    use wisland_core::shape::PointF;
    for layered in [false, true] {
        let window = if layered {
            IslandWindow::new_layered(900., 680., "region test", false)
        } else {
            IslandWindow::new(900., 680., "region test")
        }
        .unwrap();
        let mut region = InputRegion::default();
        let mut geom = IslandGeometry::default();
        geom.poke_at(PointF::new(450., 18.), 1.);
        for _ in 0..60 {
            geom.step(1. / 60.);
        }
        let paths = geom.build_paths();
        region.sync(&window, &geom, &paths, layered, true);
        if layered {
            assert!(matches!(region, InputRegion::Unrestricted));
        } else {
            assert!(matches!(region, InputRegion::Bounded(_, dpi) if dpi == window.dpi_scale()));
        }
        geom.begin_drag();
        region.sync(&window, &geom, &geom.build_paths(), layered, true);
        assert!(matches!(region, InputRegion::Unrestricted));
    }
}

#[test]
fn region_tracks_dpi_even_when_logical_bounds_are_unchanged() {
    let bounds = RectF {
        x: 100.,
        y: 0.,
        w: 210.,
        h: 34.,
    };
    for dpi in [1., 1.25, 1.5, 1.75, 2., 2.5, 3.] {
        let region = InputRegion::Bounded(bounds, dpi);
        assert!(!region.needs_update(bounds, dpi, false));
        assert!(region.needs_update(bounds, dpi + 0.25, true));
        assert!(region.needs_update(bounds, dpi + 0.25, false));
    }
}

pub(crate) fn needs_region_update(old: RectF, next: RectF, moving: bool) -> bool {
    // The native region extends 20 DIP beyond these bounds. Keep at least
    // 10 DIP for the outer shadow, then tighten only on the settling frame.
    let growth = [
        old.x - next.x,
        old.y - next.y,
        next.x + next.w - old.x - old.w,
        next.y + next.h - old.y - old.h,
    ];
    growth
        .into_iter()
        .any(|d| d > 10. || (!moving && d.abs() > 3.))
}

pub(crate) fn body_bounds(geom: &IslandGeometry) -> RectF {
    geom.body_rect()
}

pub(crate) fn breath_band_px(geom: &IslandGeometry) -> f32 {
    let depth = if geom.edge.is_horizontal() {
        geom.h.x
    } else {
        geom.w.x
    };
    (depth * BREATH_BAND.0).clamp(BREATH_BAND.1, BREATH_BAND.2)
}

pub(crate) fn default_tray_items() -> Vec<TrayMenuItem> {
    vec![
        TrayMenuItem::Command {
            id: CMD_SETTINGS,
            label: "设置".into(),
        },
        TrayMenuItem::Command {
            id: CMD_TOGGLE_EXPAND,
            label: "展开 / 收起".into(),
        },
        TrayMenuItem::Command {
            id: CMD_TOGGLE_PASSTHROUGH,
            label: "切换穿透模式".into(),
        },
        TrayMenuItem::Separator,
        TrayMenuItem::Command {
            id: CMD_THEME_AUTO,
            label: "主题：跟随背景自动".into(),
        },
        TrayMenuItem::Command {
            id: CMD_THEME_LIGHT,
            label: "主题：浅色毛玻璃".into(),
        },
        TrayMenuItem::Command {
            id: CMD_THEME_DARK,
            label: "主题：深色毛玻璃".into(),
        },
        TrayMenuItem::Command {
            id: CMD_THEME_ROUGE,
            label: "主题：胭脂撞色".into(),
        },
        TrayMenuItem::Command {
            id: CMD_THEME_SKY,
            label: "主题：晴空渐变".into(),
        },
        TrayMenuItem::Separator,
        TrayMenuItem::Command {
            id: CMD_AUTOSTART,
            label: if wisland_win32::is_autostart_enabled() {
                "✓ 开机自动启动".into()
            } else {
                "开机自动启动".into()
            },
        },
        TrayMenuItem::Command {
            id: CMD_CHECK_UPDATE,
            label: "检查更新".into(),
        },
        TrayMenuItem::Command {
            id: CMD_OPEN_LOGS,
            label: "打开日志目录".into(),
        },
        TrayMenuItem::Separator,
        TrayMenuItem::Command {
            id: CMD_EXIT,
            label: "退出 Wisland".into(),
        },
    ]
}

impl AppState<'_> {
    pub(crate) fn process_settings_and_weather(&mut self, now: Instant) {
        if let Some(request) = self.settings_request.take() {
            let selected = wisland_render::SETTINGS_CATEGORIES
                .iter()
                .position(|entry| entry.0 == request);
            if let Some(panel) = self.settings_panel.as_mut() {
                panel.raise(selected, &self.config);
            } else {
                match SettingsPanel::open(
                    &self.renderer,
                    &self.config,
                    self.placement.work,
                    self.placement.dpi,
                    selected.unwrap_or(self.last_settings_category),
                    self.plugins.metas(),
                ) {
                    Ok(mut panel) => {
                        if self.update_installing {
                            panel.set_update_label(Some("正在更新…".into()), &self.config);
                        } else if let Some(info) = &self.pending_update {
                            panel.set_update_label(
                                Some(format!("立即更新到 {}", info.version)),
                                &self.config,
                            );
                        }
                        self.settings_panel = Some(panel);
                    }
                    Err(error) => {
                        warn!(%error,"could not open preferences");
                        let _ = self
                            .tx
                            .send(AsyncMsg::Captured("设置窗口打开失败".into(), false));
                    }
                }
            }
        }
        let panel_action = self
            .settings_panel
            .as_mut()
            .and_then(|panel| panel.poll(&self.config, &self.config_path, self.theme.palette()));
        if let Some(action) = panel_action {
            let panel = self.settings_panel.as_mut().expect("open preferences");
            match action {
                PanelAction::Close => {
                    self.last_settings_category = panel.category();
                    self.health_generation += 1;
                    self.settings_panel = None;
                }
                PanelAction::Save | PanelAction::SaveAndClose => {
                    match settings_input::apply(
                        &panel.draft,
                        &self.config,
                        &self.config_path,
                        self.window,
                        &mut self.hotkeys,
                        self.knowledge_store.as_ref(),
                    ) {
                        Ok(next) => {
                            if next != self.config {
                                self.apply_previous =
                                    Some(std::mem::replace(&mut self.config, next));
                            }
                            if matches!(action, PanelAction::SaveAndClose) {
                                self.last_settings_category = panel.category();
                                self.health_generation += 1;
                                self.settings_panel = None;
                            } else {
                                panel.saved(&self.config);
                            }
                        }
                        Err(error) => panel.status(error),
                    }
                }
                PanelAction::CheckConnection => {
                    self.health_generation += 1;
                    panel.status("正在检查连接…".into());
                    let cfg = panel.draft.config.clone();
                    let tx = self.tx.clone();
                    let generation = self.health_generation;
                    self.rt.spawn(async move {
                        let status = check_knowledge_health(&cfg).await;
                        let _ = tx.send(AsyncMsg::KnowledgeHealth(generation, status));
                    });
                }
                PanelAction::CheckUpdate => {
                    if self.update_installing {
                        panel.status("正在下载并安装更新，请稍候…".into());
                    } else if self.pending_update.is_some() {
                        self.start_pending_update(now);
                    } else {
                        panel.status("正在检查更新…".into());
                        crate::workers::spawn_update_check(
                            &self.rt,
                            &self.config,
                            &self.tx,
                            self.window.hwnd(),
                        );
                    }
                }
                PanelAction::InstallPlugin => {
                    let owner_hwnd = panel.hwnd();
                    if let Some(selected) =
                        wisland_win32::pick_open_file(owner_hwnd, "选择插件 manifest.json")
                    {
                        let now_secs = now.duration_since(self.t_start).as_secs_f64();
                        let path = PathBuf::from(selected);
                        match self.plugins.install_external(&path, now_secs, &self.config) {
                            Ok((meta, effects)) => {
                                self.expanded.plugin_tabs = self.plugins.tab_infos();
                                sync_tabs(&self.config, &mut self.expanded);
                                self.plugins.sync_active_view(&mut self.expanded);
                                if let Some(panel) = self.settings_panel.as_mut() {
                                    panel.set_plugins(self.plugins.metas(), &self.config);
                                    panel.status(format!(
                                        "已安装并热加载插件：{} ({})",
                                        meta.name, meta.id
                                    ));
                                }
                                self.apply_plugin_effects(effects, now);
                                self.dirty = true;
                            }
                            Err(err) => {
                                if let Some(panel) = self.settings_panel.as_mut() {
                                    panel.status(format!("安装失败：{err}"));
                                }
                            }
                        }
                    }
                }
                PanelAction::UninstallPlugin => {
                    let externals = self.plugins.external_metas();
                    if externals.is_empty() {
                        panel.status("当前没有已安装的外部插件可卸载".into());
                    } else {
                        let items: Vec<TrayMenuItem> = externals
                            .iter()
                            .enumerate()
                            .map(|(i, m)| TrayMenuItem::Command {
                                id: (i + 1) as u16,
                                label: format!("卸载 {} ({})", m.name, m.id),
                            })
                            .collect();
                        if let Some(choice) = panel.choose_menu(&items)
                            && let Some(target) =
                                externals.get(usize::from(choice).saturating_sub(1))
                        {
                            let target_id = target.id;
                            let target_name = target.name.clone();
                            match self.plugins.uninstall_external(target_id) {
                                Ok(()) => {
                                    self.expanded.plugin_tabs = self.plugins.tab_infos();
                                    sync_tabs(&self.config, &mut self.expanded);
                                    self.plugins.sync_active_view(&mut self.expanded);
                                    if let Some(panel) = self.settings_panel.as_mut() {
                                        panel.set_plugins(self.plugins.metas(), &self.config);
                                        panel.status(format!("已卸载外部插件：{target_name}"));
                                    }
                                    self.dirty = true;
                                }
                                Err(err) => {
                                    if let Some(panel) = self.settings_panel.as_mut() {
                                        panel.status(format!("卸载失败：{err}"));
                                    }
                                }
                            }
                        }
                    }
                }
                PanelAction::ReloadPlugins => {
                    let now_secs = now.duration_since(self.t_start).as_secs_f64();
                    let (count, effects) = self.plugins.reload_external(now_secs, &self.config);
                    self.expanded.plugin_tabs = self.plugins.tab_infos();
                    sync_tabs(&self.config, &mut self.expanded);
                    self.plugins.sync_active_view(&mut self.expanded);
                    if let Some(panel) = self.settings_panel.as_mut() {
                        panel.set_plugins(self.plugins.metas(), &self.config);
                        panel.status(format!("已热重载 {count} 个外部插件"));
                    }
                    self.apply_plugin_effects(effects, now);
                    self.dirty = true;
                }
            }
        }

        if let Some(previous) = self.apply_previous.take() {
            let next = self.config.island();
            let changed = |key: &str| self.config.get(key) != previous.get(key);
            if changed("island") {
                let previous_island = previous.island();
                if next.edge != previous_island.edge
                    || next.pos != previous_island.pos
                    || next.screen != previous_island.screen
                    || changed("island.screen_name")
                {
                    let (work, target_dpi) = IslandWindow::monitor_work_rect(
                        next.screen as usize,
                        self.config
                            .get_str("island.screen_name")
                            .unwrap_or_default(),
                    );
                    self.placement = Placement::new(work, target_dpi);
                    let (width, height) = self.compact.size_hint_for_edge(next.edge);
                    let was_expanded = self.geom.expanded;
                    self.geom = IslandGeometry::new(
                        work,
                        next.edge,
                        next.pos as f32,
                        width * self.scale,
                        height * self.scale,
                    );
                    self.geom.set_layout_scale(self.scale);
                    self.geom.set_expanded(
                        was_expanded,
                        page_content_height(&self.expanded) * self.scale,
                    );
                    self.pointer_press = None;
                }
                self.theme.set_mode(next.theme);
                self.geom.motion_mode = next.motion;
                self.window.set_keep_on_top(next.keep_on_top);
                self.excluded = self
                    .window
                    .set_exclude_from_capture(next.exclude_from_capture)
                    && next.exclude_from_capture;
                if next.exclude_from_capture != self.isl_cfg.exclude_from_capture {
                    self.backdrop_needs_refresh = true;
                }
                self.passthrough = next.passthrough;
                self.window.set_passthrough(self.passthrough);
                self.expanded.home.passthrough = self.passthrough;
                self.expanded.home.pinned = next.expand_mode == "always";
                self.last_service_poll = now;
                self.service_events.invalidate(now);
                if changed("island.avoid_other_islands")
                    && self.config.get_bool("island.avoid_other_islands") == Some(false)
                {
                    self.placement.adjust_for_blockers(
                        self.window,
                        &mut self.geom,
                        next.pos as f32,
                        false,
                    );
                }
                if next.font_family != self.isl_cfg.font_family {
                    if let Err(error) = self.renderer.set_font_family(&next.font_family) {
                        if let Some(settings) = self.settings_panel.as_mut() {
                            settings.status(format!("字体应用失败：{error}"));
                        }
                    } else {
                        self.compact.label_width =
                            self.renderer.measure_media_text(&self.compact.media_label);
                    }
                }
                if next.expand_mode != self.isl_cfg.expand_mode {
                    self.hover_enter_at = None;
                    self.hover_leave_at = None;
                    if next.expand_mode == "always" || next.expand_mode == "never" {
                        self.geom.set_expanded(
                            next.expand_mode == "always",
                            page_content_height(&self.expanded) * self.scale,
                        );
                    }
                }
                let cycle_changed = changed("island.compact_view")
                    || changed("island.auto_cycle_s")
                    || changed("island.compact_cycle_items")
                    || changed("island.compact_cycle_durations");
                if cycle_changed {
                    self.compact_cycle =
                        crate::frame_loop::CompactCycleSchedule::from_config(&self.config);
                    self.base_view = self.compact_cycle.initial_view(&next.compact_view);
                    self.wheel_view = None;
                    self.rotation_elapsed = Duration::ZERO;
                }
                if changed("island.pet_pack")
                    || changed("island.pet_fit")
                    || changed("island.pet_cycle_s")
                    || changed("island.gaze_cycle_s")
                    || wisland_render::pet_pack::take_dirty()
                {
                    self.pet.configure(&self.config);
                }
                self.hover_expand_ms = self.config.get_u64("island.hover_expand_ms").unwrap_or(120);
                self.collapse_delay_ms = self
                    .config
                    .get_u64("island.collapse_delay_ms")
                    .unwrap_or(320);
                self.hover_expand = self.config.get_bool("island.hover_expand").unwrap_or(true);
                self.hide_fullscreen = self
                    .config
                    .get_bool("island.hide_fullscreen")
                    .unwrap_or(true);
                if !self.hide_fullscreen {
                    self.fs_hidden = false;
                    self.window.show();
                }
                self.compact_on_maximize = self
                    .config
                    .get_bool("island.compact_on_maximize")
                    .unwrap_or(true);
                if !self.compact_on_maximize {
                    self.minimized_for_maximize = false;
                    self.show_normal_compact = false;
                }
                self.blur_interval = Duration::from_secs_f64(1.0 / next.blur_fps.max(1) as f64);
                sync_tabs(&self.config, &mut self.expanded);
                self.isl_cfg = next;
            }
            if changed("updates") && !self.update_installing {
                self.pending_update = None;
                if let Some(panel) = self.settings_panel.as_mut() {
                    panel.set_update_label(None, &self.config);
                }
            }
            if changed("media") {
                self.media_auto_show = self.config.get_bool("media.auto_show").unwrap_or(true);
                if changed("media.priority") {
                    let _ = self
                        .media_tx
                        .send(MediaCommand::Priority(extract_string_list(
                            &self.config,
                            "media.priority",
                        )));
                }
                if changed("media.bilibili_subtitle_mode")
                    && self
                        .config
                        .get_bool("media.bilibili_bridge")
                        .unwrap_or(true)
                    && let Some(cached) = &self.bilibili_cache
                    && crate::bilibili_bridge::titles_match(
                        &self.compact.media_title,
                        &cached.title,
                    )
                {
                    let mode = crate::bilibili_bridge::SubtitleMode::parse(
                        self.config.get_str("media.bilibili_subtitle_mode"),
                    );
                    if let Some(track) = cached.build_track(mode) {
                        self.lyrics_track = Some(std::sync::Arc::new(track));
                        self.line_index = None;
                        self.dirty = true;
                    }
                }
                if changed("media.lyrics")
                    || changed("media.online_details")
                    || changed("media.bilibili_bridge")
                    || changed("media.lyrics_sources")
                    || changed("media.lyrics_custom_url")
                {
                    if changed("media.bilibili_bridge") {
                        self.bilibili_bridge.abort();
                        self.bilibili_cache = None;
                        self.bilibili_bridge = crate::bilibili_bridge::spawn_bilibili_bridge(
                            &self.rt,
                            self.config
                                .get_bool("media.bilibili_bridge")
                                .unwrap_or(true),
                            &self.tx,
                        );
                    }
                    if let Some(job) = self.lyrics_job.take() {
                        job.abort();
                    }
                    self.lyrics_service = None;
                    if let Some(job) = self.details_job.take() {
                        job.abort();
                    }
                    self.track_details = Default::default();
                    self.lyric_generation += 1;
                    self.lyric_key = None;
                    self.lyrics_track = None;
                    self.compact.media_title.clear();
                    self.compact.lyric_line = None;
                }
            }
            if changed("weather") {
                self.weather_reset_cache = changed("weather.units") || changed("weather.api_key");
                self.weather_refresh = true;
            }
            if changed("notify") || changed("dsh") {
                sync_message_modules(
                    &self.config,
                    &mut self.expanded,
                    &mut self.compact,
                    &mut self.message_kinds,
                    &mut self.body_preview,
                );
                if changed("notify.modules")
                    || changed("notify.toast_apps")
                    || changed("notify.flash_processes")
                    || changed("dsh")
                {
                    self.flash_processes = extract_flash_processes(&self.config);
                    self.notify_worker.abort();
                    self.notify_worker = spawn_notifications(&self.rt, &self.config, &self.tx);
                }
            }
            if changed("notify.popup")
                || changed("island.exclude_from_capture")
                || changed("island.screen_name")
            {
                self.desktop_popups = notifications::DesktopPopups::configured(
                    &self.config,
                    self.placement.work,
                    self.placement.dpi,
                );
            }
            if changed("island.onboarding_done")
                && self.config.get_bool("island.onboarding_done") == Some(false)
            {
                self.expanded.onboarding_step = Some(0);
            }
            if changed("translate") {
                translation::sync_view(&self.config, &mut self.expanded.translate);
            }
            if changed("launcher") {
                self.expanded.home.launcher = home_state::extract_home_launchers(&self.config);
                let max_scroll = HomeLayout::new(RectF {
                    x: 0.0,
                    y: 0.0,
                    w: EXP_W - PAD * 2.0,
                    h: 240.0,
                })
                .max_scroll(self.expanded.home.launcher.len());
                self.expanded.home.launcher_scroll =
                    self.expanded.home.launcher_scroll.clamp(0.0, max_scroll);
                self.launcher_icons_pending = true;
            }
            if changed("clipboard.max") {
                self.clip_max = self.config.get_u64("clipboard.max").unwrap_or(10) as usize;
            }
            if changed("clash")
                && let Some(ctrl_tx) = &self.ctrl_tx
            {
                let next_dir = self
                    .config
                    .get_str("clash.config_dir")
                    .map(|dir| PathBuf::from(expand_env_vars(dir)))
                    .unwrap_or_default();
                let _ = ctrl_tx.send(ControlCommand::SetConfigDir(next_dir));
            }
            if changed("knowledge") {
                sync_knowledge_hint(&self.config, &mut self.expanded);
                self.knowledge_sync.abort();
                let tx = self.tx.clone();
                self.knowledge_sync = self.rt.spawn(sync_queue(
                    PathBuf::from(crate::resources::KNOWLEDGE_DIR),
                    self.config.clone(),
                    move || {
                        let _ = tx.send(AsyncMsg::KnowledgeChanged);
                    },
                ));
                if let Some(store) = &self.knowledge_store {
                    sync_knowledge_views(store, &mut self.expanded);
                }
            }
            if changed("stocks") || changed("island.hidden_tabs") {
                self.expanded.m4.stocks.retain(|row| row.market == "fund");
                self.restart_stocks();
            }
            self.dirty = true;
        }
        if self.weather_refresh {
            self.weather_refresh = false;
            self.weather_worker.abort();
            self.weather_generation += 1;
            let desired = self
                .weather_pending_selection
                .take()
                .or_else(|| self.weather_cities.get(self.weather_selected).cloned());
            let next_cities = weather_ui::cities(&self.config);
            let next_data = next_cities
                .iter()
                .map(|city| {
                    if self.weather_reset_cache {
                        return None;
                    }
                    self.weather_cities
                        .iter()
                        .position(|previous| weather_ui::same_city(previous, city))
                        .and_then(|index| self.weather_data[index].clone())
                })
                .collect();
            self.weather_reset_cache = false;
            self.weather_selected = desired
                .as_ref()
                .and_then(|city| {
                    next_cities
                        .iter()
                        .position(|entry| weather_ui::same_city(entry, city))
                })
                .unwrap_or(0);
            self.weather_cities = next_cities;
            self.weather_data = next_data;
            weather_ui::sync_views(
                &self.weather_cities,
                &self.weather_data,
                self.weather_selected,
                &mut self.expanded,
                &mut self.compact,
            );
            self.weather_worker = self.rt.spawn(weather_ui::run_weather_worker(
                self.weather_wake.clone(),
                self.config.clone(),
                self.weather_cities.clone(),
                self.weather_generation,
                self.tx.clone(),
            ));
            self.dirty = true;
        }
        if self
            .weather_status_until
            .is_some_and(|deadline| now >= deadline)
        {
            self.weather_status_until = None;
            self.expanded.m4.weather_status = if self.expanded.m4.weather.temp_text.is_empty() {
                String::new()
            } else {
                self.expanded.m4.weather.error.clone()
            };
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod knowledge_hint_tests {
    use super::*;

    #[test]
    fn intentional_capture_only_never_prompts_for_a_folder() {
        let mut cfg = Config::default();
        let mut view = ExpandedRenderState::default();
        sync_knowledge_hint(&cfg, &mut view);
        assert!(view.knowledge_banner.is_some());
        cfg.set("knowledge.local_archive", false.into());
        sync_knowledge_hint(&cfg, &mut view);
        assert!(view.knowledge_banner.is_none());
    }
}

#[test]
fn clipboard_search_uses_full_text_and_preserves_card_targets() {
    use wisland_core::shape::RectF;
    use wisland_render::{ClipboardTarget, layout_expanded_hit_zones};

    let mut store = ClipboardStore::default();
    store.push_text("不相关", 30);
    for i in 0..12 {
        store.push_text(&format!("{i} {}中文Rust", "a".repeat(410)), 30);
    }
    let path = std::path::Path::new("synthetic.json");
    let mut state = ExpandedRenderState {
        active_tab: PageKey::Clipboard,
        knowledge_query: "独立".into(),
        ..Default::default()
    };
    let body = RectF {
        x: 0.,
        y: 0.,
        w: 480.,
        h: 420.,
    };
    sync_clipboard_views(&store, path, &mut state);
    let zones = layout_expanded_hit_zones(body, &state);
    assert!(zones.hit_search(zones.inline_search_btn.unwrap().center()));
    let clear = zones.clipboard_clear_btn.unwrap().center();
    state.search_query_mut().push_str("中文rUsT");
    sync_clipboard_views(&store, path, &mut state);
    assert_eq!(state.clipboard_cards.len(), 12);
    assert!(!state.clipboard_cards[0].preview.contains("中文"));
    let zones = layout_expanded_hit_zones(body, &state);
    assert!(zones.clipboard_max_scroll > 0.);
    assert_eq!(zones.hit_clipboard_target(clear), None);
    assert!(zones.hit_search_clear(zones.search_clear_btn.unwrap().center()));
    state.clipboard_scroll = zones.clipboard_max_scroll;
    let zones = layout_expanded_hit_zones(body, &state);
    let (id, card) = zones.clipboard_cards.last().unwrap();
    assert_eq!(
        zones.hit_clipboard_target(card.center()),
        Some(ClipboardTarget::Copy(id.clone()))
    );
    assert_eq!(
        zones.hit_clipboard_target(zones.clipboard_pins.last().unwrap().1.center()),
        Some(ClipboardTarget::Pin(id.clone()))
    );
    store.toggle_pin(id);
    sync_clipboard_views(&store, path, &mut state);
    assert_eq!(&state.clipboard_cards[0].id, id);
    state.clipboard_scroll = 0.;
    let top = layout_expanded_hit_zones(body, &state);
    assert_eq!(
        top.hit_clipboard_target(top.clipboard_deletes[0].1.center()),
        Some(ClipboardTarget::Delete(id.clone()))
    );
    store.remove(id);
    sync_clipboard_views(&store, path, &mut state);
    assert_eq!(state.clipboard_cards.len(), 11);
    state.search_query_mut().push('无');
    sync_clipboard_views(&store, path, &mut state);
    let empty = layout_expanded_hit_zones(body, &state);
    assert!(empty.clipboard_cards.is_empty());
    assert_eq!(empty.clipboard_max_scroll, 0.);
    assert!(empty.search_clear_btn.is_some() && empty.clipboard_clear_btn.is_none());
    state.search_query_mut().clear();
    sync_clipboard_views(&store, path, &mut state);
    assert_eq!(state.clipboard_cards.len(), 12);
    assert_eq!(state.knowledge_query, "独立");
}
