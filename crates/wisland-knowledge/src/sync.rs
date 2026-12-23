use std::path::Path;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

use super::{KnowledgeStore, KnowledgeTask, TaskState, get_task, index_task, now};
use crate::{
    KnowledgeError,
    client::{KnowledgeHttpClient, TaskResponse},
    interview::{extract_interview_questions, finalize_interview},
    obsidian::{NoteWriteResult, navigation, write_note_with_config},
};

impl KnowledgeStore {
    /// Advances one durable queue item. Network requests run outside SQLite transactions.
    pub async fn sync_step(
        &mut self,
        client: Option<&KnowledgeHttpClient>,
        vault: Option<&Path>,
    ) -> Result<bool, KnowledgeError> {
        if self.hold_mismatched_sources()? {
            return Ok(true);
        }
        let clock = now();
        if let Some(client) = client {
            let pending = self.db.query_row(
                "SELECT * FROM tasks WHERE cancel_pending!=0 AND retry_at<=? AND destination=? ORDER BY retry_at,created LIMIT 1",
                params![clock,self.destination],
                KnowledgeTask::from_row,
            ).optional()?;
            if let Some(task) = pending {
                let remote = if task.remote.is_empty() {
                    &task.id
                } else {
                    &task.remote
                };
                let outcome = client.cancel(remote).await;
                let (pending, error, delay) = match outcome {
                    Ok(response) if response.state == "cancelled" => (false, "", 0.0),
                    Ok(_) => (true, "云端正在取消", 5.0),
                    Err(_) => (true, "云端清理将在连接恢复后重试", 15.0),
                };
                self.db.execute(
                    "UPDATE tasks SET cancel_pending=?,error=?,retry_at=? WHERE id=? AND cancel_pending!=0",
                    params![pending, error, clock + delay, task.id],
                )?;
                return Ok(true);
            }
        }
        if let Some(vault) = vault
            && self.write_received(vault)?
        {
            return Ok(true);
        }
        let Some(client) = client else {
            return Ok(false);
        };
        let reprocess = self.db.query_row(
            "SELECT * FROM tasks WHERE disposition='active' AND reprocess_pending=1 AND remote!=''
             AND cancel_pending=0 AND editing=0 AND retry_at<=? AND destination=? ORDER BY retry_at,created LIMIT 1",
            params![clock,self.destination], KnowledgeTask::from_row,
        ).optional()?;
        if let Some(task) = reprocess {
            match client.retry(&task.remote, task.unlimited).await {
                Ok(()) => {
                    self.db.execute(
                        "UPDATE tasks SET reprocess_pending=0,state='remote',result='',error='',
                         retry_at=0,progress=-1,stage='云端排队',attempts=0 WHERE id=? AND remote=?
                         AND disposition='active' AND cancel_pending=0",
                        params![task.id, task.remote],
                    )?;
                }
                Err(_) => {
                    self.db.execute(
                        "UPDATE tasks SET error='云端重试尚未完成',retry_at=? WHERE id=? AND remote=? AND reprocess_pending=1",
                        params![clock + 15.0, task.id, task.remote],
                    )?;
                }
            }
            return Ok(true);
        }
        let task = self
            .db
            .query_row(
                "SELECT * FROM tasks WHERE disposition='active' AND cancel_pending=0 AND editing=0
             AND draft='' AND retry_at<=? AND destination=?
             AND ((state IN ('queued','uploading','retry','remote') AND
                    NOT (sent!=0 AND remote='' AND metadata_version>sent_version))
                    OR (state IN ('done','source_only') AND ack=0 AND remote!=''))
             ORDER BY retry_at,created,id LIMIT 1",
                params![clock, self.destination],
                KnowledgeTask::from_row,
            )
            .optional()?;
        let Some(task) = task.map(|task| self.resolve_source(task)) else {
            return Ok(false);
        };

        let acknowledge = matches!(task.state, TaskState::Done | TaskState::SourceOnly);
        let outcome = if acknowledge {
            client.acknowledge(&task.remote).await
        } else if task.remote.is_empty() {
            let updated = self.db.execute(
                "UPDATE tasks SET state='uploading',sent=1,sent_version=metadata_version,
                 stage='正在上传',progress=0 WHERE id=? AND disposition='active'
                 AND cancel_pending=0 AND editing=0 AND draft='' AND metadata_version=?
                 AND processing_mode=? AND remote='' AND destination=? AND local_run='' AND state IN ('queued','uploading','retry','remote')",
                params![task.id, task.metadata_version, task.processing_mode,self.destination],
            )?;
            if updated == 0 {
                return Ok(false);
            }
            let categories = self.vault_config.effective_categories(vault);
            match client
                .upload_with_context(
                    &task,
                    &categories,
                    &self.vault_config.profile,
                    &self.vault_config.custom_prompt,
                )
                .await
            {
                Ok(remote) => {
                    // Preserve the server ID even if the user cancels while upload is in flight.
                    self.db.execute(
                        "UPDATE tasks SET remote=? WHERE id=?",
                        params![remote, task.id],
                    )?;
                    self.db.execute(
                        "UPDATE tasks SET state='remote',error='',stage='云端排队',progress=-1,
                         retry_at=0,attempts=0 WHERE id=? AND disposition='active' AND cancel_pending=0",
                        [&task.id],
                    )?;
                    return Ok(true);
                }
                Err(error) => Err(error),
            }
        } else {
            match client.poll(&task.remote).await {
                Ok(response) => self.apply_remote_result(&task, response),
                Err(error) => Err(error),
            }
        };
        match outcome {
            Ok(()) if acknowledge => {
                self.db.execute(
                    "UPDATE tasks SET ack=1,error=CASE WHEN error LIKE '笔记已保存%' THEN error ELSE '' END,attempts=0 WHERE id=? AND remote=?",
                    params![task.id, task.remote],
                )?;
            }
            Ok(()) => {}
            Err(error) => {
                let attempts = task.attempts.saturating_add(1).clamp(1, 64);
                let delay = (5_u64 << attempts.min(6)).min(300);
                let message = match error {
                    KnowledgeError::Http(error) => error.status().map_or_else(
                        || "知识服务连接失败，将自动重试".to_owned(),
                        |status| format!("知识服务返回 HTTP {}", status.as_u16()),
                    ),
                    error => error.to_string().chars().take(200).collect(),
                };
                self.db.execute(
                    "UPDATE tasks SET state=?,error=?,attempts=?,retry_at=?,stage='',progress=-1
                     WHERE id=? AND disposition='active' AND cancel_pending=0 AND remote=?",
                    params![
                        if acknowledge {
                            task.state.as_str()
                        } else {
                            "retry"
                        },
                        message,
                        attempts,
                        now() + delay as f64,
                        task.id,
                        task.remote
                    ],
                )?;
            }
        }
        Ok(true)
    }

    pub(super) fn receive_result(
        &mut self,
        task: &KnowledgeTask,
        mut result: Value,
        local_run: &str,
    ) -> Result<(), KnowledgeError> {
        validate_result(&result)?;
        if task.interview_mode && result["local_archive"] != true {
            let points = string_items(&result["points"]);
            let text = [
                task.edited_body.as_deref(),
                Some(task.body.as_str()),
                result["content_text"].as_str(),
                result["original"].as_str(),
            ]
            .into_iter()
            .flatten()
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default();
            let (questions, visible) = extract_interview_questions(&task.kind, text, &points);
            result["points"] = json!(visible);
            result["interview_questions"] = json!(questions);
            finalize_interview(&mut result, &task.name);
        }
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let applied = transaction.execute(
            "UPDATE tasks SET state='received',result=?,error='',retry_at=0,stage='待写入笔记',
             progress=-1,attempts=0,local_run='' WHERE id=? AND disposition='active'
             AND cancel_pending=0 AND remote=? AND local_run=?",
            params![
                serde_json::to_string(&result)?,
                task.id,
                task.remote,
                local_run
            ],
        )?;
        if applied != 0
            && let Some(updated) = get_task(&transaction, &task.id)?
        {
            index_task(&transaction, &updated)?;
        }
        transaction.commit()?;
        Ok(())
    }

    fn apply_remote_result(
        &mut self,
        task: &KnowledgeTask,
        response: TaskResponse,
    ) -> Result<(), KnowledgeError> {
        if response.id != task.remote {
            return Err(KnowledgeError::InvalidInput("知识服务返回了不同的任务 ID"));
        }
        if response.state == "ready" {
            let result = response
                .result
                .ok_or(KnowledgeError::InvalidInput("云端结果为空"))?;
            self.receive_result(task, result, "")?;
            return Ok(());
        }
        let (state, error, stage, delay, reset_remote) = match response.state.as_str() {
            "failed" => ("failed", response.error.as_str(), "", 0., false),
            "quota" => ("quota", response.error.as_str(), "", 0., false),
            "expired" => ("queued", "", "", 0., true),
            "cancelled" | "cancelling" => ("failed", "云端任务已取消", "", 0., false),
            "queued" | "processing" => (
                "remote",
                "",
                if response.stage.is_empty() {
                    if response.state == "queued" {
                        "云端排队"
                    } else {
                        "AI 整理中"
                    }
                } else {
                    &response.stage
                },
                5.,
                false,
            ),
            _ => return Err(KnowledgeError::InvalidInput("知识服务返回了未知状态")),
        };
        self.apply_remote_update(
            task,
            state,
            error,
            stage,
            response.progress,
            delay,
            reset_remote,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_remote_update(
        &self,
        task: &KnowledgeTask,
        state: &str,
        error: &str,
        stage: &str,
        progress: i64,
        delay: f64,
        reset_remote: bool,
    ) -> Result<(), KnowledgeError> {
        self.db.execute(
            "UPDATE tasks SET state=?,error=?,stage=?,progress=?,retry_at=?,attempts=0,
             remote=CASE WHEN ? THEN '' ELSE remote END WHERE id=? AND disposition='active'
             AND cancel_pending=0 AND remote=?",
            params![
                state,
                error.chars().take(300).collect::<String>(),
                stage.chars().take(120).collect::<String>(),
                if (0..=100).contains(&progress) {
                    progress
                } else {
                    -1
                },
                now() + delay,
                reset_remote,
                task.id,
                task.remote
            ],
        )?;
        Ok(())
    }

    pub(super) fn write_received(&mut self, vault: &Path) -> Result<bool, KnowledgeError> {
        let task = self
            .db
            .query_row(
                "SELECT * FROM tasks WHERE disposition='active' AND state='received' AND editing=0
             AND draft='' AND cancel_pending=0 ORDER BY created,id LIMIT 1",
                [],
                KnowledgeTask::from_row,
            )
            .optional()?;
        let Some(task) = task.map(|task| self.resolve_source(task)) else {
            return Ok(false);
        };
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = transaction
            .query_row(
                "SELECT * FROM tasks WHERE id=? AND editing=0 AND draft='' AND cancel_pending=0",
                [&task.id],
                |row| {
                    Ok((
                        KnowledgeTask::from_row(row)?,
                        row.get::<_, String>("pending_copy_path")?,
                    ))
                },
            )
            .optional()?;
        let Some((current, copy_path)) = current else {
            return Ok(false);
        };
        if current.disposition != "active"
            || current.state != TaskState::Received
            || current.metadata_version != task.metadata_version
            || current.result != task.result
            || current.note_path != task.note_path
            || current.note_hash != task.note_hash
            || current.manual_note != task.manual_note
        {
            return Ok(false);
        }
        // Hold a SQLite write reservation through publishing so cancellation cannot race the vault write.
        let mut task = task;
        if !copy_path.is_empty() {
            task.note_path = copy_path;
            task.note_hash.clear();
            task.manual_note = false;
        }
        let mut result: Value = serde_json::from_str(&task.result).unwrap_or_default();
        if task.interview_mode
            && result["interview_questions"].is_array()
            && finalize_interview(&mut result, &task.name)
        {
            task.result = serde_json::to_string(&result)?;
            transaction.execute(
                "UPDATE tasks SET result=? WHERE id=?",
                params![task.result, task.id],
            )?;
            index_task(&transaction, &task)?;
        }
        let organize =
            self.organize && (result["status"] == "processed" || result["local_archive"] == true);
        if organize {
            navigation::link(&transaction, vault, &task, &mut result)?;
        }
        let folder =
            super::filing::route(&transaction, vault, &task, &mut result, &self.vault_config)?;
        if task.note_path.is_empty() && self.vault_config.preset == crate::LayoutPreset::Existing {
            let mut saved: Value = serde_json::from_str(&task.result)?;
            for key in ["category", "remembered", "needs_filing"] {
                if let Some(value) = result.get(key) {
                    saved[key] = value.clone();
                }
            }
            transaction.execute(
                "UPDATE tasks SET result=? WHERE id=?",
                params![saved.to_string(), task.id],
            )?;
        }
        if self.vault_config.options.link_history {
            navigation::link_history(vault, &task, &mut result, &self.vault_config);
        }
        task.result = serde_json::to_string(&result)?;
        let written = validate_result(&result).and_then(|()| {
            write_note_with_config(
                vault,
                &task,
                result["title"].as_str().unwrap_or_default(),
                result["summary"].as_str().unwrap_or_default(),
                &string_items(&result["points"]),
                &folder,
                &self.vault_config,
            )
        });
        let (state, mut error, path, hash) = match written {
            Ok(NoteWriteResult::Written {
                note_path,
                note_hash,
            }) => (
                if result["status"] == "source_only" {
                    "source_only"
                } else {
                    "done"
                },
                String::new(),
                note_path,
                note_hash,
            ),
            Ok(NoteWriteResult::Conflict) => (
                "conflict",
                "笔记已在外部修改".into(),
                current.note_path,
                current.note_hash,
            ),
            Err(error) => (
                "failed",
                error.to_string().chars().take(300).collect(),
                current.note_path,
                current.note_hash,
            ),
        };
        if organize
            && (state == "done" || (state == "source_only" && result["local_archive"] == true))
            && let Err(reason) = navigation::record(
                &transaction,
                vault,
                &task,
                &path,
                &result,
                self.vault_config.index_path(),
            )
        {
            tracing::warn!(%reason, "could not update knowledge navigation");
            error = "笔记已保存，索引有手动修改或无法写入".into();
        }
        transaction.execute(
            "UPDATE tasks SET state=?1,error=?2,note_path=?3,note_hash=?4,stage='',progress=-1,retry_at=0,
             manual_note=CASE WHEN pending_copy_path!='' AND ?1 IN ('done','source_only') THEN 0 ELSE manual_note END,
             pending_copy_path=CASE WHEN ?1='failed' THEN pending_copy_path ELSE '' END WHERE id=?5",
            params![state, error, path, hash, task.id],
        )?;
        transaction.commit()?;
        Ok(true)
    }
}

fn validate_result(result: &Value) -> Result<(), KnowledgeError> {
    let valid = matches!(result["status"].as_str(), Some("processed" | "source_only"))
        && [
            "title",
            "summary",
            "original",
            "source_url",
            "warning",
            "content_text",
        ]
        .iter()
        .all(|field| result.get(field).is_none_or(Value::is_string))
        && ["points", "tags"].iter().all(|field| {
            result.get(field).is_none_or(|value| {
                value
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string))
            })
        })
        && result
            .get("metadata_version")
            .is_none_or(|version| version.as_u64().is_some());
    if valid {
        Ok(())
    } else {
        Err(KnowledgeError::InvalidInput("服务器返回了无效结果"))
    }
}

fn string_items(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CaptureOptions, INTERVIEW_FOLDER, tests::TempDir};
    use std::fs;

    fn receive_interview(temp: &TempDir, source: &str, result: Value) -> (KnowledgeStore, String) {
        let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
        let (task, _) = store
            .capture_text(
                source,
                None,
                &[],
                "私人备注",
                CaptureOptions {
                    interview_mode: true,
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .db
            .execute(
                "UPDATE tasks SET remote=id, sent=1, state='remote' WHERE id=?",
                [&task.id],
            )
            .unwrap();
        let remote = store.get(&task.id).unwrap().unwrap();
        let reply =
            serde_json::from_value(json!({"id":task.id,"state":"ready","result":result})).unwrap();
        store.apply_remote_result(&remote, reply).unwrap();
        fs::create_dir_all(temp.0.join("vault/.obsidian")).unwrap();
        (store, task.id)
    }

    #[test]
    fn interview_uses_verified_questions_and_links_each_note_to_one_attachment() {
        let temp = TempDir::new();
        let first = "如果一次远程调用的重试可能造成重复写入，你会怎么设计幂等机制来保证数据一致性?";
        let (mut store, id) = receive_interview(
            &temp,
            &format!("面试官：{first}\nA/B？\nA:B？"),
            json!({"title":"通用标题","status":"source_only","index_only":true,
                "points":[format!("【面试题目】{}",json!([first,"A/B？","A:B？","A:B？","虚构？"])),"要点"],
                "related_notes":[{"path":"复习.md"},{"path":"坏]]链接.md"}]}),
        );
        let vault = temp.0.join("vault");
        let folder = vault.join(INTERVIEW_FOLDER);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("A_B？.md"), "已有笔记").unwrap();
        assert!(store.write_received(&vault).unwrap());
        let task = store.get(&id).unwrap().unwrap();
        assert_eq!(task.state, TaskState::Done);
        assert_eq!(
            task.note_path,
            format!("{INTERVIEW_FOLDER}/{}.md", first.replace('?', "？"))
        );
        let main = fs::read_to_string(vault.join(&task.note_path)).unwrap();
        assert!(main.contains(&format!("# {first}\n")));
        assert!(main.contains("私人备注") && main.contains("[[复习]]"));
        assert!(!main.contains("坏]]") && !main.contains("虚构"));
        assert_eq!(store.list_active(Some("虚构"), None).unwrap().len(), 0);
        assert_eq!(
            fs::read_to_string(folder.join("A_B？.md")).unwrap(),
            "已有笔记"
        );
        for (n, title) in [(2, "A/B？"), (3, "A:B？")] {
            let stem = format!("A_B？-{n}");
            assert!(main.contains(&format!("[[{INTERVIEW_FOLDER}/{stem}]]")));
            let sibling = fs::read_to_string(folder.join(format!("{stem}.md"))).unwrap();
            assert!(sibling.contains(&format!("# {title}\n")));
            assert!(sibling.contains(&format!("[[{}]]", task.note_path.trim_end_matches(".md"))));
            assert!(sibling.contains("[[05 Resources/Attachments/"));
        }
        assert_eq!(
            fs::read_dir(vault.join("05 Resources/Attachments"))
                .unwrap()
                .count(),
            1
        );
        let sibling = folder.join("A_B？-2.md");
        let edited = fs::read_to_string(&sibling).unwrap() + "用户编辑";
        fs::write(&sibling, &edited).unwrap();
        store
            .transition_state(&id, TaskState::Received, "")
            .unwrap();
        assert!(store.write_received(&vault).unwrap());
        assert_eq!(fs::read_to_string(sibling).unwrap(), edited);
        assert_eq!(fs::read_dir(folder).unwrap().count(), 4);
    }

    #[test]
    fn custom_para_writes_questions_materials_resources_and_index_without_legacy_paths() {
        let cfg = crate::VaultConfig {
            options: crate::vault::VaultOptions {
                resources: "05 参考资料".into(),
                attachments: "05 参考资料/附件".into(),
                inbox: "01 收件箱".into(),
                interview_questions: "03 面试准备/01 面试题目".into(),
                interview_materials: "03 面试准备/02 复习资料".into(),
                index: "00 首页导航/Wisland 索引.md".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let temp = TempDir::new();
        let vault = temp.0.join("vault");
        let (mut store, id) = receive_interview(
            &temp,
            "什么是幂等？\n如何重试？",
            json!({"status":"processed","points":[format!("【面试题目】{}",json!(["什么是幂等？","如何重试？"]))]}),
        );
        store.set_vault_config(cfg.clone());
        store.set_organizer_enabled(true);
        assert!(store.write_received(&vault).unwrap());
        let task = store.get(&id).unwrap().unwrap();
        assert_eq!(task.note_path, "03 面试准备/01 面试题目/什么是幂等？.md");
        let sibling =
            fs::read_to_string(vault.join("03 面试准备/01 面试题目/如何重试？.md")).unwrap();
        assert!(sibling.contains("[[05 参考资料/附件/"));
        assert!(sibling.contains("[[00 首页导航/Wisland 索引]]"));
        assert!(
            fs::read_to_string(vault.join(cfg.index_path()))
                .unwrap()
                .contains("03 面试准备/01 面试题目/什么是幂等？")
        );
        let (mut other, other_id) = receive_interview(
            &temp,
            "一段背景资料",
            json!({"status":"processed","title":"资料卡"}),
        );
        other.set_vault_config(cfg.clone());
        assert!(other.write_received(&vault).unwrap());
        assert_eq!(
            other.get(&other_id).unwrap().unwrap().note_path,
            "03 面试准备/02 复习资料/资料卡.md"
        );
        let ordinary = store.enqueue_text("工程记录", None, &[], "").unwrap();
        let data = json!({"status":"processed","index_only":true,"category":"技术开发","title":"工程记录"});
        assert_eq!(
            cfg.note_folder(
                &ordinary,
                &json!({"status":"source_only","index_only":true}),
                Some(&vault)
            ),
            "01 收件箱"
        );
        store.receive_result(&ordinary, data, "").unwrap();
        assert!(store.write_received(&vault).unwrap());
        assert!(vault.join("05 参考资料/技术开发/工程记录.md").is_file());
        for old in [
            "面试准备",
            "05 Resources",
            "10 Knowledge Hub",
            "00 Inbox收件箱",
        ] {
            assert!(!vault.join(old).exists());
        }
    }

    #[test]
    fn pending_rust_interview_uses_the_first_question_after_upgrade() {
        let temp = TempDir::new();
        let (mut store, id) =
            receive_interview(&temp, "什么是幂等？", json!({"status":"processed"}));
        let old = json!({"title":"通用标题","status":"source_only","interview_questions":["什么是幂等？"]});
        store
            .db
            .execute(
                "UPDATE tasks SET result=? WHERE id=?",
                params![old.to_string(), id],
            )
            .unwrap();
        assert!(store.write_received(&temp.0.join("vault")).unwrap());
        let task = store.get(&id).unwrap().unwrap();
        assert_eq!(
            task.note_path,
            format!("{INTERVIEW_FOLDER}/什么是幂等？.md")
        );
        assert_eq!(task.state, TaskState::Done);
        assert_eq!(store.list_active(Some("通用标题"), None).unwrap().len(), 0);
    }

    #[test]
    fn interview_does_not_mark_unverified_or_unreadable_material_as_done() {
        for (source, read_state) in [("没有题目", "available"), ("虚构？", "unavailable")] {
            let temp = TempDir::new();
            let (mut store, id) = receive_interview(
                &temp,
                source,
                json!({"status":"processed",
                "title":"  复盘  ","read_state":read_state,"points":[r#"【面试题目】["虚构？"]"#]}),
            );
            let vault = temp.0.join("vault");
            assert!(store.write_received(&vault).unwrap());
            let task = store.get(&id).unwrap().unwrap();
            assert_eq!(task.state, TaskState::SourceOnly);
            let result: Value = serde_json::from_str(&task.result).unwrap();
            assert_eq!(result["sufficient"], false);
            assert_eq!(result["interview_questions"], json!([]));
            assert_eq!(result["title"], "复盘");
        }
    }
}
