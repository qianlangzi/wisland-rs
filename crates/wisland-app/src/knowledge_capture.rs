use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

use wisland_core::config::Config;
use wisland_knowledge::{
    CaptureOptions, KnowledgeStore, KnowledgeTask, TaskState,
    client::KnowledgeHttpClient,
    is_obsidian_vault,
    tunnel::{SshTunnel, SshTunnelConfig},
};
use wisland_win32::{IslandWindow, TrayMenuItem, expand_env_vars, launch_app, prompt_text};

use crate::knowledge_config::{
    KnowledgeMode, build_llm_model, destination, endpoint, mode, vault_config, vault_dir,
};

pub enum Material {
    File(PathBuf),
    Text(String),
    Image(&'static str, Vec<u8>),
}

pub struct CaptureRequest {
    pub materials: Vec<Material>,
    pub options: CaptureOptions,
    destination: String,
}

impl CaptureRequest {
    pub fn new(materials: Vec<Material>, config: &Config) -> Self {
        let local = mode(config) == KnowledgeMode::Local;
        Self {
            materials,
            destination: destination(config),
            options: CaptureOptions {
                max_bytes: config
                    .get_u64("knowledge.max_upload_mb")
                    .unwrap_or(256)
                    .saturating_mul(1024 * 1024),
                delay_seconds: if local {
                    0
                } else {
                    config.get_u64("knowledge.upload_delay_s").unwrap_or(10)
                },
                local_only: if local {
                    !config.get_bool("knowledge.local_archive").unwrap_or(true)
                } else {
                    !config.get_bool("knowledge.auto_upload").unwrap_or(true)
                },
                interview_mode: !local
                    && config.get_bool("knowledge.interview_mode").unwrap_or(false),
            },
        }
    }
}

pub fn run_capture_worker(
    root: PathBuf,
    requests: mpsc::Receiver<CaptureRequest>,
    report: impl Fn(String, bool),
) {
    let mut queue = None;
    loop {
        let request = if queue.is_some() {
            match requests.recv_timeout(crate::resources::IDLE_GRACE) {
                Ok(request) => request,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    queue = None;
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(request) = requests.recv() else { break };
            request
        };
        let store = match &mut queue {
            Some(store) => store,
            None => match KnowledgeStore::open_queue(&root) {
                Ok(store) => queue.insert(store),
                Err(error) => {
                    report(format!("无法打开知识库队列：{error}"), false);
                    continue;
                }
            },
        };
        store.set_destination(request.destination);
        let mut saved = 0;
        let mut duplicates = 0;
        let mut failures = Vec::new();
        for material in request.materials {
            let result = match material {
                Material::File(path) => store.capture_file(&path, request.options),
                Material::Text(text) => store.capture_text(&text, None, &[], "", request.options),
                Material::Image(extension, bytes) => {
                    store.capture_image(extension, &bytes, request.options)
                }
            };
            match result {
                Ok((task, true)) if matches!(task.disposition.as_str(), "trash" | "removed") => {
                    failures.push("材料在回收站中，可右键恢复到本机".into());
                }
                Ok((_, true)) => duplicates += 1,
                Ok((_, false)) => saved += 1,
                Err(error) => failures.push(error.to_string()),
            }
        }
        let mode = if request.options.interview_mode {
            "面试"
        } else {
            "资料"
        };
        let mut summary = format!("{mode} · 已保存 {saved} 项 · 重复 {duplicates} 项");
        if let Some(error) = failures.first() {
            summary.push_str(&format!(" · 失败 {} 项：{error}", failures.len()));
        }
        // On shutdown, continue draining queued captures until the sender closes.
        report(summary, saved > 0);
    }
}

struct RemoteConnection {
    client: Option<KnowledgeHttpClient>,
    ssh: Option<SshTunnelConfig>,
    tunnel: SshTunnel,
    reconnect_at: Instant,
}

impl RemoteConnection {
    fn new(config: &Config) -> Self {
        let get = |key| config.get_str(key).unwrap_or_default().trim();
        let url = endpoint(config);
        let token = get("knowledge.token");
        let use_ssh = mode(config) == KnowledgeMode::Ssh;
        let ssh = use_ssh.then(|| SshTunnelConfig {
            host: get("knowledge.ssh_host").into(),
            user: get("knowledge.ssh_user").into(),
            key_path: PathBuf::from(expand_env_vars(get("knowledge.ssh_key"))),
            port: config
                .get_u64("knowledge.ssh_port")
                .unwrap_or(22)
                .try_into()
                .unwrap_or(0),
            local_port: config
                .get_u64("knowledge.ssh_local_port")
                .unwrap_or(18767)
                .try_into()
                .unwrap_or(0),
            remote_port: config
                .get_u64("knowledge.ssh_remote_port")
                .unwrap_or(8767)
                .try_into()
                .unwrap_or(0),
        });
        let client = if url.is_empty() || token.is_empty() {
            None
        } else {
            KnowledgeHttpClient::new(&url, token)
                .inspect_err(
                    |error| tracing::warn!(%error, "invalid knowledge service configuration"),
                )
                .ok()
        };
        Self {
            client,
            ssh,
            tunnel: SshTunnel::new(),
            reconnect_at: Instant::now(),
        }
    }

    fn connected_client(&mut self) -> Option<&KnowledgeHttpClient> {
        if self.client.is_some()
            && let Some(ssh) = &self.ssh
            && Instant::now() >= self.reconnect_at
            && !self.tunnel.is_running().unwrap_or(false)
        {
            self.reconnect_at = Instant::now() + Duration::from_secs(15);
            if let Err(error) = self.tunnel.start(ssh) {
                tracing::warn!(%error, "could not start knowledge SSH tunnel");
            }
        }
        let connected = self.ssh.is_none() || self.tunnel.is_running().unwrap_or(false);
        self.client.as_ref().filter(|_| connected)
    }
}

pub async fn sync_queue(root: PathBuf, config: Config, changed: impl Fn()) {
    let run_mode = mode(&config);
    let vault = vault_dir(&config);
    let vault_cfg = vault_config(&config, vault.as_deref());
    let organizer = config
        .get_bool("knowledge.organizer_enabled")
        .unwrap_or(true);
    let local_archive = config.get_bool("knowledge.local_archive").unwrap_or(true);

    let model = if run_mode == KnowledgeMode::Direct {
        match build_llm_model(&config) {
            Ok(model) => Some(model),
            Err(error) => {
                tracing::warn!(%error, "direct knowledge LLM not configured");
                return;
            }
        }
    } else {
        None
    };

    let Some(mut store) = KnowledgeStore::open_queue(&root)
        .inspect_err(|error| tracing::warn!(%error, "could not open knowledge sync queue"))
        .ok()
    else {
        return;
    };
    // A configured sync queue must resume after a crash even if its page stays closed.
    if let Err(error) = store.reset_editing() {
        tracing::warn!(%error, "could not clear stale knowledge editor state");
    }
    match store.recover_local_runs() {
        Ok(0) => {}
        Ok(_) => changed(),
        Err(error) => {
            tracing::warn!(%error, "could not recover local knowledge tasks");
            return;
        }
    }
    store.set_organizer_enabled(organizer);
    store.set_vault_config(vault_cfg);
    store.set_destination(destination(&config));
    if let Err(error) = store.bind_legacy_tasks(matches!(
        run_mode,
        KnowledgeMode::Server | KnowledgeMode::Ssh
    )) {
        tracing::warn!(%error, "could not bind knowledge destination");
        return;
    }
    let mut remote = matches!(run_mode, KnowledgeMode::Server | KnowledgeMode::Ssh)
        .then(|| RemoteConnection::new(&config));
    let mut interval = tokio::time::interval(Duration::from_millis(2500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let step = match run_mode {
            KnowledgeMode::Local if !local_archive || vault.is_none() => return,
            KnowledgeMode::Local | KnowledgeMode::Direct => {
                store
                    .sync_step_local(model.as_ref(), vault.as_deref(), local_archive)
                    .await
            }
            KnowledgeMode::Server | KnowledgeMode::Ssh => {
                let client = remote.as_mut().and_then(RemoteConnection::connected_client);
                store.sync_step(client, vault.as_deref()).await
            }
        };
        match step {
            Ok(true) => changed(),
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "knowledge sync step failed"),
        }
    }
}

#[test]
fn local_cloud_and_ssh_choose_the_same_endpoint_as_the_health_check() {
    let mut config = Config::default();
    config.set(
        "knowledge.server_url",
        serde_json::json!("http://127.0.0.1:18768/"),
    );
    assert_eq!(endpoint(&config), "http://127.0.0.1:18768");
    config.set(
        "knowledge.server_url",
        serde_json::json!("https://example.org/knowledge/"),
    );
    assert_eq!(endpoint(&config), "https://example.org/knowledge");
    config.set("knowledge.mode", serde_json::json!("ssh"));
    assert_eq!(endpoint(&config), "http://127.0.0.1:18767");
}

pub(crate) fn open_note(vault: &std::path::Path, relative: &str) -> Result<(), String> {
    let path = wisland_knowledge::obsidian::existing_note(vault, relative)
        .map_err(|error| error.to_string())?;
    let string = path.to_string_lossy();
    let clean = string.strip_prefix(r"\\?\").unwrap_or(&string);
    let target = if let Some(unc) = clean.strip_prefix(r"UNC\") {
        format!(r"\\{unc}")
    } else {
        clean.to_owned()
    };
    let launched = if is_obsidian_vault(vault) {
        let mut url = reqwest::Url::parse("obsidian://open").expect("Obsidian URI");
        url.query_pairs_mut().append_pair("path", &target);
        launch_app(url.as_str())
    } else {
        launch_app(&target)
    };
    if !launched {
        return Err("无法打开笔记文件".into());
    }
    Ok(())
}

pub fn card_menu(
    window: &IslandWindow,
    store: &mut KnowledgeStore,
    task: &KnowledgeTask,
    config: &Config,
) -> Result<(), String> {
    store.set_destination(destination(config));
    let item = |id, label: &str| TrayMenuItem::Command {
        id,
        label: label.into(),
    };
    let mut menu = Vec::new();
    if matches!(task.disposition.as_str(), "trash" | "removed") {
        if window.choose_menu(&[item(7, "恢复到本机（不自动上传）")]) == Some(7)
            && !store
                .restore_local(&task.id)
                .map_err(|error| error.to_string())?
        {
            return Err("材料已不在回收站".into());
        }
        return Ok(());
    }
    let vault = vault_dir(config);
    let obsidian = vault.as_deref().is_some_and(is_obsidian_vault);
    if !task.note_path.is_empty() {
        menu.push(item(
            1,
            if obsidian {
                "在 Obsidian 打开笔记"
            } else {
                "打开生成的笔记"
            },
        ));
    }
    if config.get_str("knowledge.layout") == Some("existing")
        && !task.interview_mode
        && !task.note_path.is_empty()
        && task.disposition == "active"
        && matches!(task.state, TaskState::Done | TaskState::SourceOnly)
    {
        menu.push(item(11, "移到分类…"));
    }
    if !task.sent && task.state != TaskState::LocalProcessing && task.note_path.is_empty() {
        if mode(config) != KnowledgeMode::Local
            && matches!(task.kind.as_str(), "text" | "document" | "url")
        {
            menu.push(item(
                10,
                if task.processing_mode == "deep" {
                    "切换为轻量索引（最多 1.6 万字）"
                } else {
                    "扩大正文读取范围（最多 6.4 万字）"
                },
            ));
        }
        menu.push(item(2, "编辑标签和处理说明"));
        menu.push(item(
            3,
            if task.kind == "text" {
                "编辑正文"
            } else {
                "编辑附件补充说明"
            },
        ));
    }
    if task.disposition == "local" && !task.cancel_pending {
        menu.push(item(
            if task.sent { 9 } else { 4 },
            if mode(config) == KnowledgeMode::Local {
                "归档到本机"
            } else {
                "提交整理"
            },
        ));
    }
    if task.disposition == "active" && task.state == TaskState::Conflict && !task.result.is_empty()
    {
        menu.push(item(8, "将整理结果另存为新笔记"));
    }
    if task.disposition == "active" && matches!(task.state, TaskState::Retry | TaskState::Failed) {
        menu.push(item(4, "重试"));
    }
    if task.disposition == "active" && task.state == TaskState::Quota {
        menu.push(item(5, "使用不限额模式继续"));
    }
    menu.push(item(6, "移入回收站"));
    match window.choose_menu(&menu) {
        Some(1) => {
            let vault = vault.ok_or_else(|| "尚未配置输出目录".to_owned())?;
            open_note(&vault, &task.note_path)?;
        }
        Some(11) => {
            let root = vault.ok_or_else(|| "请先选择知识库".to_string())?;
            let cfg = vault_config(config, Some(&root));
            let folders = cfg.selected_folders(&root);
            if folders.is_empty() {
                return Err("请先到知识设置中勾选允许分类的目录".into());
            }
            if let Some(index) = crate::settings_input::choose(window, &folders) {
                let folder = &folders[index];
                let detail = format!(
                    "{}\n移入 {folder}？\n\n仅移动这份笔记，不修改其他笔记中指向旧位置的链接。{}",
                    task.note_path,
                    if cfg.options.remember {
                        "有标签时将记住第一个标签的分类。"
                    } else {
                        ""
                    }
                );
                if wisland_win32::confirm_choice(window.hwnd(), "移动笔记", &detail) {
                    store.set_organizer_enabled(
                        config
                            .get_bool("knowledge.organizer_enabled")
                            .unwrap_or(true),
                    );
                    store.set_vault_config(cfg);
                    store
                        .file_note(&root, &task.id, folder)
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        Some(10) => {
            if !store
                .set_deep_read(&task.id, task.processing_mode != "deep")
                .map_err(|error| error.to_string())?
            {
                return Err("材料已经开始处理，无法更改读取范围".into());
            }
        }
        Some(action @ (2 | 3)) => {
            if !store
                .start_capture_edit(&task.id)
                .map_err(|error| error.to_string())?
            {
                return Err("条目状态已更新，请刷新后再编辑".into());
            }
            let result = edit_capture(window, store, task, action);
            store
                .finish_capture_edit(&task.id)
                .map_err(|error| error.to_string())?;
            result?;
        }
        Some(action @ (4 | 5 | 8 | 9)) => {
            if mode(config) == KnowledgeMode::Local
                && !config.get_bool("knowledge.local_archive").unwrap_or(true)
            {
                return Err("请先在知识设置中启用本地 Markdown 归档".into());
            }
            let changed = match action {
                8 => store.request_save_copy(&task.id),
                9 => store.resubmit_local(&task.id),
                _ => store.request_retry(&task.id, action == 5),
            }
            .map_err(|error| error.to_string())?;
            if !changed {
                return Err("请检查材料状态，确认没有待保存的草稿后重试".into());
            }
        }
        Some(6) => store
            .soft_remove(&task.id)
            .map_err(|error| error.to_string())?,
        _ => {}
    }
    Ok(())
}

fn edit_capture(
    window: &IslandWindow,
    store: &mut KnowledgeStore,
    task: &KnowledgeTask,
    action: u16,
) -> Result<(), String> {
    let (tags, instructions, edited) = if action == 2 {
        let Some(tags) = prompt_text(
            window.hwnd(),
            "编辑标签，每行一个",
            &task.user_tags.join("\n"),
            true,
        ) else {
            return Ok(());
        };
        let Some(instructions) =
            prompt_text(window.hwnd(), "编辑处理说明", &task.instructions, true)
        else {
            return Ok(());
        };
        let tags = tags
            .lines()
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect();
        (tags, instructions, task.edited_body.clone())
    } else {
        use std::io::Read;
        let initial = if let Some(edited) = &task.edited_body {
            edited.clone()
        } else if task.kind != "text" {
            String::new()
        } else if task.body.is_empty() {
            let mut text = String::new();
            std::fs::File::open(&task.path)
                .and_then(|file| file.take(100_001).read_to_string(&mut text))
                .map_err(|_| "无法以 UTF-8 读取原文")?;
            text
        } else {
            task.body.clone()
        };
        if initial.encode_utf16().count() > 100_000 {
            return Err("正文超过编辑窗口容量".into());
        }
        let Some(body) = prompt_text(window.hwnd(), &task.name, &initial, true) else {
            return Ok(());
        };
        if body == initial {
            return Ok(());
        }
        (
            task.user_tags.clone(),
            task.instructions.clone(),
            Some(body),
        )
    };
    store
        .update_metadata(&task.id, &tags, &instructions, edited.as_deref())
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_without_opening_the_page_drains_pending_requests_on_shutdown() {
        let root = std::env::temp_dir().join(format!("wisland-queue-{}", uuid::Uuid::new_v4()));
        let (tx, rx) = mpsc::channel();
        let mut config = Config::default();
        config.set("knowledge.auto_upload", serde_json::json!(false));
        for body in ["one", "two"] {
            tx.send(CaptureRequest::new(
                vec![Material::Text(body.into())],
                &config,
            ))
            .unwrap();
        }
        drop(tx);
        run_capture_worker(root.clone(), rx, |summary, saved| {
            assert!(saved, "{summary}")
        });
        let store = KnowledgeStore::open_queue(&root).unwrap();
        assert_eq!(store.card_list("", None, false, 10).unwrap().total, 2);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn local_archiving_is_independent_of_upload_and_interview_settings() {
    let mut config = Config::default();
    config.set("knowledge.auto_upload", serde_json::json!(false));
    config.set("knowledge.interview_mode", serde_json::json!(true));
    let options = CaptureRequest::new(vec![], &config).options;
    assert!(!options.local_only);
    assert!(!options.interview_mode);
    assert_eq!(options.delay_seconds, 0);
}
