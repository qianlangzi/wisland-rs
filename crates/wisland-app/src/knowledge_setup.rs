//! Vault setup is staged in a clone because the settings panel auto-saves
//! each action. Cancelling a picker or preview must leave the live draft intact.
use crate::{
    knowledge_config::{KnowledgeMode, mode, vault_config, vault_dir},
    settings_input::choose,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use wisland_core::config::Config;
use wisland_knowledge::{
    LayoutPreset,
    vault::{self, MAX_CATEGORIES},
};
use wisland_win32::{IslandWindow, confirm_choice, pick_folder, pick_open_file, view_text};

fn root(config: &Config) -> Result<PathBuf, String> {
    vault_dir(config)
        .filter(|p| p.is_dir())
        .ok_or_else(|| "请先选择已有的保存位置".into())
}

fn relative(root: &Path, picked: &str) -> Result<String, String> {
    let root = root.canonicalize().map_err(|_| "无法读取知识库")?;
    let path = Path::new(picked)
        .canonicalize()
        .map_err(|_| "无法读取所选路径")?;
    let path = path
        .strip_prefix(&root)
        .map_err(|_| "请选择知识库内的文件或子目录")?
        .to_string_lossy()
        .replace('\\', "/");
    if path.is_empty() || path.split('/').any(|s| s.starts_with('.')) {
        return Err("请选择非隐藏子目录或文件".into());
    }
    Ok(path)
}

fn choose_subfolder(
    owner: &IslandWindow,
    root: &Path,
    title: &str,
) -> Result<Option<String>, String> {
    let Some(picked) = pick_folder(owner.hwnd(), title) else {
        return Ok(None);
    };
    let path = relative(root, &picked)?;
    if !vault::is_folder(root, &path) {
        return Err("请检查目录名，避免特殊符号或过长路径".into());
    }
    Ok(Some(path))
}

pub fn preview(config: &Config) -> String {
    let dir = vault_dir(config);
    let cfg = vault_config(config, dir.as_deref());
    let ai = mode(config) != KnowledgeMode::Local;
    if !ai && config.get_bool("knowledge.local_archive") == Some(false) {
        return "仅保存到本机队列，不生成文件，也不调用 AI。".into();
    }
    let inbox = cfg.inbox_folder();
    let allowed = if cfg.preset == LayoutPreset::Existing {
        dir.as_deref()
            .map(|root| cfg.selected_folders(root))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let interview = config.get_bool("knowledge.interview_mode") == Some(true)
        && ai
        && cfg.preset != LayoutPreset::Inbox;
    let folder = if interview {
        cfg.interview_folder().to_owned()
    } else if !ai {
        inbox.into()
    } else {
        let first = if cfg.preset == LayoutPreset::Existing {
            allowed.first().cloned()
        } else {
            cfg.effective_categories(dir.as_deref()).into_iter().next()
        };
        match cfg.preset {
            LayoutPreset::Existing => first.unwrap_or_else(|| inbox.into()),
            LayoutPreset::Simple => format!("Wisland/{}", first.unwrap_or_default()),
            LayoutPreset::Para => {
                format!("{}/{}", cfg.resource_folder(), first.unwrap_or_default())
            }
            LayoutPreset::Inbox | LayoutPreset::Flat => inbox.into(),
        }
    };
    let path = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut summary = format!(
        "笔记示例    {path}示例笔记.md\n附件目录    {}",
        cfg.attachment_folder()
    );
    if interview {
        summary.push_str(&format!(
            "\n未提取出题目    {}",
            cfg.interview_material_folder()
        ));
    }
    if cfg.preset == LayoutPreset::Para {
        summary.push_str(&format!(
            "\n资源根目录    {}\n收件箱        {}",
            cfg.resource_folder(),
            cfg.inbox_folder()
        ));
    }
    if cfg.preset == LayoutPreset::Existing {
        summary.push_str(&format!(
            "\n待分类        {inbox}\n允许目录    {} 个",
            allowed.len()
        ));
        if ai && !allowed.is_empty() {
            summary.push_str("\n以下目录名会随任务发送给所选服务与模型：\n");
            summary.push_str(&allowed.join("\n"));
        }
    }
    if config.get_bool("knowledge.organizer_enabled") == Some(true) {
        summary.push_str(&format!("\n总索引        {}", cfg.index_path()));
    }
    if !cfg.options.template.is_empty() {
        summary.push_str(&format!("\n笔记模板    {}", cfg.options.template));
    }
    summary
}

fn propose(config: &Config, dir: &Path, layout: &str) -> Config {
    let mut next = config.clone();
    if vault_dir(config).as_deref() != Some(dir) {
        for key in [
            "knowledge.inbox",
            "knowledge.attachments",
            "knowledge.index",
            "knowledge.template",
            "knowledge.resources",
            "knowledge.interview_questions",
            "knowledge.interview_materials",
        ] {
            next.set(key, json!(""));
        }
        next.set("knowledge.folders", json!([]));
        next.set("knowledge.link_history", json!(false));
        next.set("knowledge.remember", json!(false));
        next.set("knowledge.categories", json!([]));
    }
    if config.get_str("knowledge.layout") != Some(layout)
        && matches!(layout, "simple" | "para" | "flat")
    {
        // An independent layout must not continue writing into the user's
        // existing inbox, attachment or index directories.
        for key in [
            "knowledge.inbox",
            "knowledge.attachments",
            "knowledge.index",
        ] {
            next.set(key, json!(""));
        }
    }
    next.set("knowledge.vault", json!(dir));
    next.set("knowledge.layout", json!(layout));
    if matches!(layout, "existing" | "inbox") {
        for (key, path) in [
            ("knowledge.attachments", vault::detect_attachments(dir)),
            ("knowledge.inbox", vault::detect_inbox(dir)),
        ] {
            if next.get_str(key).unwrap_or_default().is_empty()
                && let Some(path) = path
            {
                next.set(key, json!(path));
            }
        }
    }
    next
}

fn pick_layout(
    owner: &IslandWindow,
    config: &mut Config,
    dir: &Path,
    advanced: bool,
) -> Result<(), String> {
    let existing = std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.take(256).flatten().any(|e| {
            !e.file_name().to_string_lossy().starts_with('.')
                && e.file_type().is_ok_and(|t| t.is_dir())
        })
    });
    let mut layouts = vec![
        ("simple", "使用独立目录 · Wisland/"),
        ("inbox", "统一放入收件箱"),
        ("existing", "沿用我的分类 · 自选目录"),
    ];
    if existing {
        layouts.swap(0, 2);
    }
    if advanced {
        layouts.extend([("para", "经典 PARA"), ("flat", "平铺到根目录")]);
    }
    let labels = layouts
        .iter()
        .enumerate()
        .map(|(i, (_, label))| {
            if i == 0 {
                format!("{label}（推荐）")
            } else {
                label.to_string()
            }
        })
        .collect::<Vec<_>>();
    let Some(i) = choose(owner, &labels) else {
        return Ok(());
    };
    let layout = layouts[i].0;
    let mut next = propose(config, dir, layout);
    if layout == "inbox"
        && next
            .get_str("knowledge.inbox")
            .unwrap_or_default()
            .is_empty()
    {
        match choose(
            owner,
            &["使用 Wisland/收件箱".into(), "选择已有收件箱…".into()],
        ) {
            Some(1) => {
                let Some(path) = choose_subfolder(owner, dir, "选择收件箱")? else {
                    return Ok(());
                };
                next.set("knowledge.inbox", json!(path));
            }
            Some(_) => {}
            None => return Ok(()),
        }
    }
    if layout == "existing" && !select_scope(owner, dir, &mut next)? {
        return Ok(());
    }
    let kind = if vault::is_obsidian_vault(dir) {
        "Obsidian 仓库"
    } else {
        "Markdown 文件夹"
    };
    let summary = format!(
        "{}\n\n{}\n\n仅处理新材料及队列中的待写入项，不搬动已有笔记。\n使用这些设置？",
        dir.display(),
        preview(&next)
    );
    if confirm_choice(owner.hwnd(), &format!("已识别{kind} · 保存预览"), &summary) {
        *config = next;
    }
    Ok(())
}

// Paged check marks keep the native menu within a small notebook display.
// A folder picker also covers paths outside the bounded discovery scan.
fn select_scope(owner: &IslandWindow, dir: &Path, config: &mut Config) -> Result<bool, String> {
    let layout = vault_config(config, Some(dir));
    let mut selected = layout.selected_folders(dir);
    let mut folders = vault::scan_existing_categories(dir);
    folders.retain(|path| path != layout.inbox_folder() && path != layout.attachment_folder());
    for folder in &selected {
        if !folders.contains(folder) {
            folders.push(folder.clone());
        }
    }
    let mut start = 0;
    const PAGE: usize = 9;
    loop {
        let end = (start + PAGE).min(folders.len());
        let mut labels = vec![
            format!("完成 · 已选 {} 个目录", selected.len()),
            "添加其他子目录…".into(),
            "清空选择 · 仅进收件箱".into(),
        ];
        labels.extend(
            folders[start..end]
                .iter()
                .map(|f| format!("{}  {f}", if selected.contains(f) { "✓" } else { "○" })),
        );
        if end < folders.len() {
            labels.push("下一页 ›".into());
        }
        if start > 0 {
            labels.push("‹ 上一页".into());
        }
        let Some(i) = choose(owner, &labels) else {
            return Ok(false);
        };
        let folder = match i {
            0 => break,
            1 => {
                let Some(folder) = choose_subfolder(owner, dir, "选择允许分类的目录")?
                else {
                    continue;
                };
                if !folders.contains(&folder) {
                    folders.push(folder.clone());
                }
                if selected.contains(&folder) {
                    continue;
                }
                folder
            }
            2 => {
                selected.clear();
                continue;
            }
            n if n - 3 < end - start => folders[start + n - 3].clone(),
            n if n - 3 == end - start && end < folders.len() => {
                start = end;
                continue;
            }
            _ => {
                start = start.saturating_sub(PAGE);
                continue;
            }
        };
        if let Some(i) = selected.iter().position(|v| v == &folder) {
            selected.remove(i);
        } else if selected.len() < MAX_CATEGORIES {
            selected.push(folder);
        } else {
            view_text(
                owner.hwnd(),
                "分类范围",
                "最多允许 24 个目录。请先取消一个选择。",
            );
        }
    }
    config.set("knowledge.folders", json!(selected));
    Ok(true)
}

pub fn edit(
    owner: &IslandWindow,
    config: &mut Config,
    key: &str,
    advanced: bool,
) -> Result<(), String> {
    match key {
        "knowledge.vault" => {
            if let Some(dir) = pick_folder(owner.hwnd(), "选择 Obsidian 仓库根目录或普通文件夹")
            {
                pick_layout(owner, config, Path::new(&dir), advanced)?;
            }
        }
        "knowledge.layout" => pick_layout(owner, config, &root(config)?, advanced)?,
        "!knowledge_preview" => view_text(
            owner.hwnd(),
            "保存预览 · 仅示例，不调用模型",
            &preview(config),
        ),
        "knowledge.folders" => {
            let dir = root(config)?;
            let mut next = config.clone();
            if select_scope(owner, &dir, &mut next)?
                && (mode(&next) == KnowledgeMode::Local
                    || confirm_choice(
                        owner.hwnd(),
                        "确认分类范围",
                        &format!("{}\n\n保存此范围？", preview(&next)),
                    ))
            {
                *config = next;
            }
        }
        "!knowledge_forget" => {
            let dir = root(config)?;
            if confirm_choice(
                owner.hwnd(),
                "清除本库分类记忆",
                "仅删除本机保存的标签与目录对应关系。继续？",
            ) {
                wisland_knowledge::KnowledgeStore::open_queue(Path::new(
                    crate::resources::KNOWLEDGE_DIR,
                ))
                .and_then(|s| s.clear_filing_rules(&dir))
                .map_err(|e| e.to_string())?;
            }
        }
        _ => {
            let dir = root(config)?;
            match choose(owner, &["选择位置…".into(), "恢复默认".into()]) {
                Some(0) if key == "knowledge.template" => {
                    if let Some(path) = pick_open_file(owner.hwnd(), "选择仓库内的 Markdown 模板")
                    {
                        let path = relative(&dir, &path)?;
                        if !path.to_ascii_lowercase().ends_with(".md") {
                            return Err("请选择 .md 文件".into());
                        }
                        config.set(key, json!(path));
                    }
                }
                Some(0) => {
                    if let Some(mut folder) = choose_subfolder(owner, &dir, "选择仓库中的子目录")?
                    {
                        if key == "knowledge.index" {
                            folder.push_str("/Wisland 索引.md");
                        }
                        config.set(key, json!(folder));
                    }
                }
                Some(_) => config.set(key, json!("")),
                None => {}
            }
        }
    }
    Ok(())
}

pub fn allow_change(owner: &IslandWindow, key: &str, value: &Value, config: &Config) -> bool {
    if config.get(key) == Some(value) {
        return true;
    }
    let message = match (key, value.as_str().unwrap_or_default()) {
        ("knowledge.mode", "direct") => {
            "会将材料预览、说明和允许的分类名交给所选模型。云端模型可能收费。可在高级设置关闭自动提交。"
        }
        ("knowledge.mode", "server" | "ssh") => {
            "会将原件、说明和允许的分类名提交到你配置的服务器。可在高级设置关闭自动提交。"
        }
        ("knowledge.mineru_mode", "cloud") => {
            "支持的文档和图片原件会上传到 MinerU 官方云端，即使使用本地模型也会上传。"
        }
        ("knowledge.mineru_mode", "self_hosted") => {
            "支持的文档和图片原件会发送给你指定的解析服务。"
        }
        _ => return true,
    };
    confirm_choice(owner.hwnd(), "启用此处理方式？", message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn preview_honors_para_overrides_and_clears_them_for_a_new_vault() {
        let mut cfg = Config::default();
        for (key, value) in [
            ("mode", "ssh"),
            ("layout", "para"),
            ("resources", "新资源"),
            ("inbox", "新收件箱"),
            ("interview_questions", "面试/原题"),
            ("interview_materials", "面试/资料"),
        ] {
            cfg.set(&format!("knowledge.{key}"), json!(value));
        }
        cfg.set("knowledge.interview_mode", json!(true));
        let text = preview(&cfg);
        for path in ["面试/原题", "面试/资料", "新资源", "新收件箱"] {
            assert!(text.contains(path), "{text}");
        }
        let next = propose(&cfg, Path::new("other-vault"), "para");
        assert_eq!(next.get_str("knowledge.resources"), Some(""));
        assert!(preview(&next).contains(wisland_knowledge::INTERVIEW_FOLDER));
    }

    #[test]
    fn setup_preview_respects_declared_scope_and_does_not_publish() {
        let dir = std::env::temp_dir().join(format!("wisland-setup-{}", uuid::Uuid::new_v4()));
        for sub in [
            ".obsidian",
            "00-收件箱",
            "资料/附件",
            "03-学习/数据库",
            "私人",
            "新仓库",
        ] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        fs::write(
            dir.join(".obsidian/app.json"),
            r#"{"attachmentFolderPath":"资料/附件"}"#,
        )
        .unwrap();
        let cfg = Config::default();
        let mut proposal = propose(&cfg, &dir, "existing");
        assert_eq!(cfg.get_str("knowledge.vault"), Some(""));
        assert!(preview(&proposal).contains("00-收件箱/示例笔记.md"));
        assert!(preview(&proposal).contains("资料/附件"));
        proposal.set("knowledge.mode", json!("direct"));
        proposal.set("knowledge.folders", json!(["03-学习/数据库"]));
        let summary = preview(&proposal);
        assert!(summary.contains("03-学习/数据库/示例笔记.md"));
        assert!(!summary.contains("私人"));
        assert!(!dir.join("Wisland").exists());
        let independent = propose(&proposal, &dir, "simple");
        assert!(preview(&independent).contains("Wisland/附件"));
        let other = propose(&proposal, &dir.join("新仓库"), "existing");
        assert_eq!(other.get("knowledge.folders"), Some(&json!([])));
        assert!(relative(&dir.join("新仓库"), dir.to_str().unwrap()).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
