use std::{future::ready, path::Path};

use rusqlite::{OptionalExtension, params};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use super::{KnowledgeStore, KnowledgeTask, now};
use crate::{
    KnowledgeError,
    pipeline::{
        self, PipelineJob,
        model::{Failure, LlmModel},
    },
    vault::local_archive_result,
};

impl KnowledgeStore {
    /// A local claim never sets sent: that flag is reserved for the server
    /// protocol, including cancellation after a lost upload response.
    pub async fn sync_step_local(
        &mut self,
        model: Option<&LlmModel>,
        vault: Option<&Path>,
        local_archive: bool,
    ) -> Result<bool, KnowledgeError> {
        if self.hold_mismatched_sources()? {
            return Ok(true);
        }
        if let Some(vault) = vault
            && self.write_received(vault)?
        {
            return Ok(true);
        }
        if model.is_none() && (!local_archive || vault.is_none()) {
            return Ok(false);
        }
        let run = Uuid::new_v4().to_string();
        let stage = if model.is_some() {
            "本机 AI 整理中"
        } else {
            "本机归档中"
        };
        let task = self.db.query_row(
            "UPDATE tasks SET state='local_processing',local_run=?1,stage=?2,error='',progress=-1
             WHERE id=(SELECT id FROM tasks WHERE disposition='active' AND cancel_pending=0
             AND editing=0 AND draft='' AND destination=?4 AND retry_at<=?3 AND remote='' AND sent=0
             AND state IN ('queued','retry') ORDER BY retry_at,created,id LIMIT 1)
             RETURNING *",
             params![run, stage, now(), self.destination],
             KnowledgeTask::from_row,
        ).optional()?;
        let Some(task) = task.map(|t| self.resolve_source(t)) else {
            return Ok(false);
        };

        let outcome = match model {
            Some(model) => self.process_local(&task, model, vault, &run).await,
            None => Ok(local_archive_result(&task)),
        };
        match outcome {
            Ok(result) => {
                self.receive_result(&task, result, &run)?;
                if let Some(vault) = vault {
                    self.write_received(vault)?;
                }
            }
            Err(error) => {
                let attempts = task.attempts.saturating_add(1).clamp(1, 64);
                let retry = matches!(error, Failure::Transient(_)) && attempts < 4;
                let retry_at = if retry {
                    now() + (20_u64 << (attempts - 1)) as f64
                } else {
                    0.0
                };
                let state = if retry { "retry" } else { "failed" };
                self.db.execute(
                    "UPDATE tasks SET state=?,error=?,attempts=?,retry_at=?,local_run='',stage='',progress=-1
                     WHERE id=? AND disposition='active' AND cancel_pending=0 AND local_run=?",
                    params![state, error.message(), attempts, retry_at, task.id, run],
                )?;
            }
        }
        Ok(true)
    }

    async fn process_local(
        &mut self,
        task: &KnowledgeTask,
        model: &LlmModel,
        vault: Option<&Path>,
        run: &str,
    ) -> Result<serde_json::Value, Failure> {
        let categories = self.vault_config.effective_categories(vault);
        let meta = pipeline::metadata(
            task,
            &categories,
            &self.vault_config.profile,
            &self.vault_config.custom_prompt,
        )
        .map_err(|_| Failure::Permanent("材料补充说明过长"))?;
        let source = read_source(task).await?;
        let job = PipelineJob {
            id: task.id.clone(),
            kind: task.kind.clone(),
            name: task.name.clone(),
            source,
            meta,
            deep: task.processing_mode == "deep",
        };
        model
            .process(job, || ready(self.check_run(&task.id, run)))
            .await
    }

    fn check_run(&mut self, id: &str, run: &str) -> Result<(), Failure> {
        let active: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=? AND local_run=? AND disposition='active' AND cancel_pending=0)",
            params![id, run], |r| r.get(0),
        ).map_err(|_| Failure::Transient("无法确认本机任务状态"))?;
        if !active {
            return Err(Failure::Permanent("任务已取消"));
        }
        Ok(())
    }
}

async fn read_source(task: &KnowledgeTask) -> Result<Vec<u8>, Failure> {
    if let Some(edited) = task.edited_body.as_ref().filter(|_| task.kind == "text") {
        return Ok(edited.as_bytes().to_vec());
    }
    const LIMIT: u64 = 256 * 1024 * 1024;
    let file = tokio::fs::File::open(&task.path)
        .await
        .map_err(|_| "无法读取本机原件")?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| "无法读取本机原件")?;
    if bytes.len() as u64 > LIMIT {
        return Err(Failure::Permanent("直连 AI 处理上限为 256 MiB"));
    }
    Ok(bytes)
}
