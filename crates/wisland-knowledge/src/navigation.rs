// Only index captures explicitly published with the organizer enabled. No vault-wide rewrites.
use super::*;
use rusqlite::{Connection, params};
use std::collections::BTreeSet;

const DEFAULT_INDEX: &str = "10 Knowledge Hub/Wisland 索引.md";

pub(super) fn append_link(
    content: &mut String,
    index_path: &str,
    note_path: &str,
    is_obsidian: bool,
) {
    let idx = if index_path.is_empty() {
        DEFAULT_INDEX
    } else {
        index_path
    };
    if is_obsidian {
        if let Some(wiki) = wiki_path(idx) {
            section(content, "知识导航", &format!("[[{wiki}]]"));
        }
    } else {
        let rel = relative_md_link(note_path, idx);
        section(content, "知识导航", &format!("[知识总索引]({rel})"));
    }
}

fn topic(task: &KnowledgeTask, result: &Value) -> String {
    let text = if task.interview_mode {
        "面试"
    } else {
        ["topic", "category"]
            .iter()
            .map(|k| field(result, k).trim())
            .find(|s| !s.is_empty())
            .unwrap_or("其他资料")
    };
    safe_name(text, 48)
}

fn keywords(task: &KnowledgeTask, result: &Value) -> BTreeSet<String> {
    task.user_tags
        .iter()
        .map(String::as_str)
        .chain(
            result["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .chain([field(result, "topic")])
        .map(|s| fold(s.trim()))
        .filter(|s| {
            s.chars().count() >= 2 && !matches!(s.as_str(), "其他资料" | "面试" | "本地收集")
        })
        .collect()
}

pub(crate) fn link(
    db: &Connection,
    vault: &Path,
    task: &KnowledgeTask,
    result: &mut Value,
) -> Result<(), KnowledgeError> {
    let root = fs::canonicalize(vault)?;
    let terms = keywords(task, result);
    result["wisland_index"] = json!(true);
    if terms.is_empty() {
        return Ok(());
    }
    let mut stmt=db.prepare("SELECT e.path,e.keywords FROM vault_entries e JOIN tasks t ON t.id=e.id
        WHERE e.vault=? AND e.id!=? AND t.disposition='active' AND (t.state='done' OR (t.state='source_only' AND t.sent=0)) ORDER BY t.created DESC LIMIT 1500")?;
    let rows = stmt.query_map(params![root.to_string_lossy(), task.id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut candidates = Vec::new();
    for row in rows {
        let (path, tags) = row?;
        let tags: BTreeSet<String> = serde_json::from_str(&tags)?;
        let overlap: Vec<_> = terms.intersection(&tags).cloned().collect();
        if !overlap.is_empty() {
            candidates.push((overlap, path))
        }
    }
    candidates.sort_by_key(|(shared, _)| std::cmp::Reverse(shared.len()));
    let mut links = result["related_notes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for (overlap, path) in candidates {
        if links.len() >= 5 {
            break;
        }
        if !links.iter().any(|v| v["path"] == path) && existing_note(&root, &path).is_ok() {
            links.push(json!({"path":path,"reason":format!("共同主题 {}",overlap.join("、"))}));
        }
    }
    result["related_notes"] = json!(links);
    Ok(())
}

pub(crate) fn record(
    db: &Connection,
    vault: &Path,
    task: &KnowledgeTask,
    path: &str,
    result: &Value,
    index_path: &str,
) -> Result<(), KnowledgeError> {
    let root = fs::canonicalize(vault)?;
    let is_obsidian = crate::vault::is_obsidian_vault(&root);
    let idx_rel = if index_path.is_empty() {
        DEFAULT_INDEX
    } else {
        index_path
    };
    let key = root.to_string_lossy();
    db.execute(
        "INSERT OR REPLACE INTO vault_entries(vault,id,path,topic,keywords) VALUES(?,?,?,?,?)",
        params![
            key,
            task.id,
            path,
            topic(task, result),
            serde_json::to_string(&keywords(task, result))?
        ],
    )?;
    let mut stmt = db.prepare(
        "SELECT e.topic,e.path FROM vault_entries e JOIN tasks t ON t.id=e.id
        WHERE e.vault=? AND t.disposition='active' ORDER BY e.topic,t.created DESC,e.id",
    )?;
    let mut body = "# Wisland 索引\n\n> 自动生成。请将个人批注放在独立笔记中。\n".to_owned();
    let mut group = String::new();
    for item in stmt.query_map([&key], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (heading, relative) = item?;
        let Some(link) = wiki_path(&relative) else {
            continue;
        };
        if heading != group {
            body.push_str(&format!("\n## {heading}\n\n"));
            group = heading
        }
        if is_obsidian {
            body.push_str(&format!("- [[{link}]]\n"));
        } else {
            let label = Path::new(&relative)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(link);
            let rel = relative_md_link(idx_rel, &relative);
            body.push_str(&format!("- [{label}]({rel})\n"));
        }
    }
    let target = vault_path(&root, idx_rel)?;
    let mut original = None;
    if let Some(file) = optional_file(&target)? {
        let mut text = String::new();
        file.take(16 * 1024 * 1024).read_to_string(&mut text)?;
        let (header, old) = text.split_once('\n').unwrap_or_default();
        if header != signature(old) {
            return Err(KnowledgeError::InvalidInput("索引已被手动修改"));
        }
        if body == old {
            return Ok(());
        }
        original = Some(format!("{:x}", Sha256::digest(text.as_bytes())));
    }
    let (stage, mut out) = StagedFile::new(&make_parent(&root, idx_rel)?)?;
    writeln!(out, "{}", signature(&body))?;
    out.write_all(body.as_bytes())?;
    out.sync_all()?;
    drop(out);
    if original.is_some() {
        if optional_file(&vault_path(&root, idx_rel)?)?
            .map(hash_reader)
            .transpose()?
            != original
        {
            return Err(KnowledgeError::InvalidInput("索引在写入前已更改"));
        }
        stage.replace(&target)?;
    } else {
        stage.publish_new(&target)?
    }
    Ok(())
}

fn signature(body: &str) -> String {
    format!(
        "<!-- wisland-index-v1 {:x} -->",
        Sha256::digest(body.as_bytes())
    )
}

/// Opt-in matching on local filenames only. Do not read note contents or
/// include any of these paths in the next prompt.
pub(crate) fn link_history(
    root: &Path,
    task: &KnowledgeTask,
    result: &mut Value,
    config: &VaultConfig,
) {
    let mut terms = keywords(task, result);
    let title = field(result, "title").trim();
    if title.chars().count() >= 2 {
        terms.insert(fold(title));
    }
    if terms.is_empty() {
        return;
    }
    let mut links = result["related_notes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut budget = 1500usize;
    for folder in config.selected_folders(root) {
        if budget == 0 || links.len() >= 5 {
            break;
        }
        let Ok(entries) = fs::read_dir(root.join(&folder)) else {
            continue;
        };
        for entry in entries.take(budget).flatten() {
            budget -= 1;
            if links.len() >= 5 {
                break;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".md") else {
                continue;
            };
            let path = format!("{folder}/{name}");
            if name.starts_with('.')
                || path == task.note_path
                || path == config.options.template
                || path == config.index_path()
                || !entry.file_type().is_ok_and(|t| t.is_file())
                || wiki_path(&path).is_none()
                || links.iter().any(|v| v["path"] == path)
            {
                continue;
            }
            let key = fold(stem);
            if terms.iter().any(|word| key.contains(word)) {
                links.push(json!({"path":path,"reason":"本机笔记标题匹配"}));
            }
        }
    }
    result["related_notes"] = json!(links);
}
