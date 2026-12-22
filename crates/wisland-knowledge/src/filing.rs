//! User-directed filing of notes owned by Wisland. Never rewrite other notes.
use super::{KnowledgeStore, KnowledgeTask, get_task, index_task};
use crate::{
    KnowledgeError, LayoutPreset, TaskState, VaultConfig,
    files::{StagedFile, fold, hash_reader},
    obsidian::{self, navigation, vault_path},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

fn rule_tag(task: &KnowledgeTask, result: &Value) -> Option<String> {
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
        .map(str::trim)
        .find(|v| !v.is_empty() && *v != "面试")
        .map(fold)
}

pub(super) fn route(
    db: &Connection,
    root: &Path,
    task: &KnowledgeTask,
    result: &mut Value,
    config: &VaultConfig,
) -> Result<String, KnowledgeError> {
    if task.note_path.is_empty() && !task.interview_mode && config.preset == LayoutPreset::Existing
    {
        // A remote reply cannot opt into learning or select an unapproved folder.
        result["remembered"] = json!(false);
        if config.options.remember
            && let Some(tag) = rule_tag(task, result)
            && let Ok(root) = root.canonicalize()
            && let Some(folder) = db
                .query_row(
                    "SELECT folder FROM filing_rules WHERE vault=? AND tag=?",
                    params![root.to_string_lossy(), tag],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            && config.selected_folders(&root).contains(&folder)
        {
            result["category"] = json!(folder);
            result["remembered"] = json!(true);
        }
        let folder = config.note_folder(task, result, Some(root));
        result["needs_filing"] = json!(folder == config.inbox_folder());
        return Ok(folder);
    }
    Ok(config.note_folder(task, result, Some(root)))
}

impl KnowledgeStore {
    pub fn clear_filing_rules(&self, root: &Path) -> Result<(), KnowledgeError> {
        self.db.execute(
            "DELETE FROM filing_rules WHERE vault=?",
            [root.canonicalize()?.to_string_lossy()],
        )?;
        Ok(())
    }

    pub fn file_note(
        &mut self,
        vault: &Path,
        id: &str,
        folder: &str,
    ) -> Result<(), KnowledgeError> {
        let root = vault.canonicalize()?;
        if self.vault_config.preset != LayoutPreset::Existing
            || !self
                .vault_config
                .selected_folders(&root)
                .iter()
                .any(|v| v == folder)
        {
            return Err(KnowledgeError::InvalidInput("请先在设置中允许此分类目录"));
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut task = get_task(&tx, id)?.ok_or(KnowledgeError::InvalidInput("找不到材料"))?;
        if task.disposition != "active"
            || task.manual_note
            || task.interview_mode
            || task.note_hash.is_empty()
            || !matches!(task.state, TaskState::Done | TaskState::SourceOnly)
        {
            return Err(KnowledgeError::InvalidInput("只能移动已归档的普通笔记"));
        }
        let old = obsidian::existing_note(&root, &task.note_path)?;
        let text = fs::read_to_string(&old)?;
        if hash_reader(text.as_bytes())? != task.note_hash {
            return Err(KnowledgeError::InvalidInput("笔记已被编辑，已保留原位置"));
        }
        let filename = old
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or(KnowledgeError::InvalidInput("文件名无效"))?;
        let next = format!("{folder}/{filename}");
        if next == task.note_path {
            return Ok(());
        }
        let dest = vault_path(&root, &next)?;
        if dest.exists() {
            return Err(KnowledgeError::InvalidInput(
                "目标已有同名文件，请选择其他目录",
            ));
        }
        let mut result: Value = serde_json::from_str(&task.result)?;
        if self.vault_config.options.remember
            && let Some(tag) = rule_tag(&task, &result)
        {
            tx.execute(
                "INSERT OR REPLACE INTO filing_rules(vault,tag,folder) VALUES(?,?,?)",
                params![root.to_string_lossy(), tag, folder],
            )?;
        }
        let old_category = result["category"].as_str().unwrap_or_default().to_owned();
        result["category"] = json!(folder);
        result["needs_filing"] = json!(false);
        let text = update_category(&text, &old_category, folder);
        let text = if crate::is_obsidian_vault(&root) {
            text
        } else {
            rebase_links(&text, &task.note_path, &next)
        };
        let (stage, mut file) = StagedFile::new(
            dest.parent()
                .ok_or_else(|| KnowledgeError::UnsafePath(dest.clone()))?,
        )?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        let old_hash = task.note_hash.clone();
        task.note_hash = hash_reader(text.as_bytes())?;
        task.note_path = next;
        task.result = serde_json::to_string(&result)?;
        tx.execute(
            "UPDATE tasks SET note_path=?,note_hash=?,result=? WHERE id=?",
            params![task.note_path, task.note_hash, task.result, id],
        )?;
        index_task(&tx, &task)?;
        stage.publish_new(&dest)?;
        tx.execute(
            "UPDATE vault_entries SET path=? WHERE vault=? AND id=?",
            params![task.note_path, root.to_string_lossy(), id],
        )?;
        if self.organize
            && navigation::record(
                &tx,
                &root,
                &task,
                &task.note_path,
                &result,
                self.vault_config.index_path(),
            )
            .is_err()
        {
            tx.execute(
                "UPDATE tasks SET error='笔记已保存，索引未更新' WHERE id=?",
                [id],
            )?;
        }
        tx.commit()?;
        // Never remove the only copy. A crash or a concurrent edit may leave
        // a duplicate, which is preferable to losing a user's changes.
        if hash_reader(File::open(&old)?)? != old_hash
            || hash_reader(File::open(&dest)?)? != task.note_hash
        {
            return Err(KnowledgeError::InvalidInput("文件发生变化，已保留两份笔记"));
        }
        fs::remove_file(old)?;
        Ok(())
    }
}

fn update_category(text: &str, old_category: &str, folder: &str) -> String {
    let Some((header, body)) = text.split_once("\n---\n") else {
        return text.to_owned();
    };
    let mut out = String::new();
    for line in header.lines() {
        // Keep literal or plugin-managed template properties intact.
        if let Some(value) = line.strip_prefix("category: ")
            && serde_json::from_str::<String>(value).is_ok_and(|v| v == old_category)
        {
            out.push_str(&format!("category: {}", json!(folder)));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out.push_str("---\n");
    out.push_str(body);
    out
}

fn rebase_links(text: &str, old: &str, new: &str) -> String {
    let links = regex::Regex::new(r"\]\(([^()\s]+)\)").expect("markdown links");
    links
        .replace_all(text, |c: &regex::Captures<'_>| {
            let target = &c[1];
            if target.starts_with(['#', '/']) || target.contains(':') {
                return c[0].to_owned();
            }
            let mut parts: Vec<_> = old.split('/').collect();
            parts.pop();
            for part in target.split('/') {
                match part {
                    "." => {}
                    ".." => {
                        if parts.pop().is_none() {
                            return c[0].to_owned();
                        }
                    }
                    _ => parts.push(part),
                }
            }
            let path = parts
                .join("/")
                .replace("%20", " ")
                .replace("%28", "(")
                .replace("%29", ")")
                .replace("%23", "#")
                .replace("%25", "%");
            format!("]({})", obsidian::relative_md_link(new, &path))
        })
        .into_owned()
}
