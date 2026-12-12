use std::path::Path;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

use super::{KnowledgeStore, KnowledgeTask, TaskState, get_task, index_task, now};
use crate::{
    INTERVIEW_FOLDER, KnowledgeError,
    client::{KnowledgeHttpClient, TaskResponse},
    interview::extract_interview_questions,
    obsidian::{NoteWriteResult, write_note},
};

impl KnowledgeStore {
    /// Advances one durable queue item. Network requests run outside SQLite transactions.
    pub async fn sync_step(
        &mut self,
        client: Option<&KnowledgeHttpClient>,
        vault: Option<&Path>,
    ) -> Result<bool, KnowledgeError> {
        let clock = now();
        if let Some(client) = client {
            let pending = self.db.query_row(
                "SELECT * FROM tasks WHERE cancel_pending!=0 AND retry_at<=? ORDER BY retry_at,created LIMIT 1",
                [clock],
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
             AND cancel_pending=0 AND editing=0 AND retry_at<=? ORDER BY retry_at,created LIMIT 1",
            [clock], KnowledgeTask::from_row,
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
             AND draft='' AND retry_at<=?
             AND ((state IN ('queued','uploading','retry','remote') AND
                    NOT (sent!=0 AND remote='' AND metadata_version>sent_version))
                    OR (state IN ('done','source_only') AND ack=0 AND remote!=''))
             ORDER BY retry_at,created,id LIMIT 1",
                [clock],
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
                 AND processing_mode=? AND remote=''",
                params![task.id, task.metadata_version, task.processing_mode],
            )?;
            if updated == 0 {
                return Ok(false);
            }
            match client.upload(&task).await {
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
                    "UPDATE tasks SET ack=1,error='',attempts=0 WHERE id=? AND remote=?",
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

    fn apply_remote_result(
        &mut self,
        task: &KnowledgeTask,
        response: TaskResponse,
    ) -> Result<(), KnowledgeError> {
        if response.id != task.remote {
            return Err(KnowledgeError::InvalidInput("知识服务返回了不同的任务 ID"));
        }
        if response.state == "ready" {
            let mut result = response
                .result
                .ok_or(KnowledgeError::InvalidInput("云端结果为空"))?;
            validate_result(&result)?;
            if task.interview_mode {
                let points = string_items(&result["points"]);
                let text = task.edited_body.as_deref().unwrap_or(&task.body);
                let (questions, visible) = extract_interview_questions(&task.kind, text, &points);
                result["points"] = json!(visible);
                result["interview_questions"] = json!(questions);
            }
            let transaction = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if transaction.execute(
                "UPDATE tasks SET state='received',result=?,error='',retry_at=0,stage='待写入笔记',
                 progress=-1,attempts=0 WHERE id=? AND disposition='active' AND cancel_pending=0 AND remote=?",
                params![serde_json::to_string(&result)?, task.id, task.remote],
            )? != 0
                && let Some(updated) = get_task(&transaction, &task.id)?
            {
                index_task(&transaction, &updated)?;
            }
            transaction.commit()?;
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

    fn write_received(&mut self, vault: &Path) -> Result<bool, KnowledgeError> {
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
                KnowledgeTask::from_row,
            )
            .optional()?;
        if current.as_ref().is_none_or(|current| {
            current.disposition != "active"
                || current.state != TaskState::Received
                || current.metadata_version != task.metadata_version
                || current.result != task.result
        }) {
            return Ok(false);
        }
        // Hold a SQLite write reservation through publishing so cancellation cannot race the vault write.
        let result: Value = serde_json::from_str(&task.result).unwrap_or_default();
        let written = validate_result(&result).and_then(|()| {
            write_note(
                vault,
                &task,
                result["title"].as_str().unwrap_or_default(),
                result["summary"].as_str().unwrap_or_default(),
                &string_items(&result["points"]),
                &note_folder(&task, &result),
            )
        });
        let (state, error, path, hash) = match written {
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
                "笔记已在 Obsidian 中修改".into(),
                task.note_path,
                task.note_hash,
            ),
            Err(error) => (
                "failed",
                error.to_string().chars().take(300).collect(),
                task.note_path,
                task.note_hash,
            ),
        };
        transaction.execute(
            "UPDATE tasks SET state=?,error=?,note_path=?,note_hash=?,stage='',progress=-1,retry_at=0 WHERE id=?",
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

fn note_folder(task: &KnowledgeTask, result: &Value) -> String {
    if task.interview_mode {
        return INTERVIEW_FOLDER.into();
    }
    let processed = result["status"] == "processed";
    if result["index_only"] == true || result["organized"] == true {
        if let Some(
            category @ ("技术开发" | "AI与工具" | "学习与方法" | "商业与经济" | "生活与兴趣"
            | "其他资料"),
        ) = result["category"].as_str()
            && processed
        {
            return format!("05 Resources/{category}");
        }
        if result["read_state"] == "unavailable" {
            return "00 Inbox收件箱/待解析".into();
        }
        return "00 Inbox收件箱/待补充".into();
    }
    if processed {
        "05 Resources/灵动岛收集"
    } else {
        "00 Inbox收件箱/灵动岛待处理"
    }
    .into()
}
