// Only index captures explicitly published with the organizer enabled. No vault-wide rewrites.
use super::*;
use rusqlite::{Connection, params};
use std::collections::BTreeSet;

const INDEX: &str = "10 Knowledge Hub/Wisland 索引.md";

pub(super) fn append_link(content: &mut String) {
    section(
        content,
        "知识导航",
        &format!("[[{}]]", wiki_path(INDEX).unwrap()),
    );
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
        .filter(|s| s.chars().count() >= 2 && !matches!(s.as_str(), "其他资料" | "面试"))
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
        WHERE e.vault=? AND e.id!=? AND t.disposition='active' AND t.state='done' ORDER BY t.created DESC LIMIT 1500")?;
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
) -> Result<(), KnowledgeError> {
    let root = fs::canonicalize(vault)?;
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
        body.push_str(&format!("- [[{link}]]\n"));
    }
    let target = vault_path(&root, INDEX)?;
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
    let (stage, mut out) = StagedFile::new(&make_parent(&root, INDEX)?)?;
    writeln!(out, "{}", signature(&body))?;
    out.write_all(body.as_bytes())?;
    out.sync_all()?;
    drop(out);
    if original.is_some() {
        if optional_file(&vault_path(&root, INDEX)?)?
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
