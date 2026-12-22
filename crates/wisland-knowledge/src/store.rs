#[path = "filing.rs"]
mod filing;
#[path = "local_sync.rs"]
mod local_sync;
#[path = "sync.rs"]
mod sync;

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::Digest;
use uuid::Uuid;

use crate::{
    KnowledgeError, TaskState, classify_filename,
    files::{StagedFile, fold, safe_name, source_hasher},
    wire_json,
};

const BASE_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY, digest TEXT UNIQUE, kind TEXT, name TEXT, path TEXT,
    created REAL, state TEXT DEFAULT 'queued', error TEXT DEFAULT '',
    remote TEXT DEFAULT '', result TEXT DEFAULT '', note_path TEXT DEFAULT '',
    note_hash TEXT DEFAULT '', attempts INTEGER DEFAULT 0, retry_at REAL DEFAULT 0,
    ack INTEGER DEFAULT 0, unlimited INTEGER DEFAULT 0, body TEXT DEFAULT '')";

const MIGRATIONS: &[(&str, &str)] = &[
    ("body", "TEXT DEFAULT ''"),
    ("disposition", "TEXT DEFAULT 'active'"),
    ("removed_at", "REAL DEFAULT 0"),
    ("cancel_pending", "INTEGER DEFAULT 0"),
    ("destination", "TEXT NOT NULL DEFAULT ''"),
    ("local_run", "TEXT NOT NULL DEFAULT ''"),
    ("sent", "INTEGER DEFAULT 0"),
    ("stage", "TEXT DEFAULT ''"),
    ("progress", "INTEGER DEFAULT -1"),
    ("user_tags", "TEXT DEFAULT '[]'"),
    ("instructions", "TEXT DEFAULT ''"),
    ("metadata_version", "INTEGER DEFAULT 0"),
    ("sent_version", "INTEGER DEFAULT -1"),
    ("editing", "INTEGER DEFAULT 0"),
    ("reprocess_pending", "INTEGER DEFAULT 0"),
    ("edited_body", "TEXT DEFAULT NULL"),
    ("edited_path", "TEXT DEFAULT ''"),
    ("manual_note", "INTEGER DEFAULT 0"),
    ("pending_copy_path", "TEXT NOT NULL DEFAULT ''"),
    ("draft", "TEXT DEFAULT ''"),
    ("processing_mode", "TEXT DEFAULT 'index'"),
    ("search_text", "TEXT DEFAULT NULL"),
    ("search_tags", "TEXT DEFAULT '[]'"),
    ("interview_mode", "INTEGER DEFAULT 0"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct KnowledgeTask {
    pub id: String,
    pub digest: String,
    pub kind: String,
    pub name: String,
    pub path: PathBuf,
    pub created: f64,
    pub state: TaskState,
    pub error: String,
    pub remote: String,
    pub result: String,
    pub note_path: String,
    pub note_hash: String,
    pub attempts: i64,
    pub retry_at: f64,
    pub ack: bool,
    pub unlimited: bool,
    pub body: String,
    pub disposition: String,
    pub removed_at: f64,
    pub cancel_pending: bool,
    pub sent: bool,
    pub stage: String,
    pub progress: i64,
    pub user_tags: Vec<String>,
    pub instructions: String,
    pub metadata_version: i64,
    pub edited_body: Option<String>,
    pub sent_version: i64,
    pub manual_note: bool,
    pub processing_mode: String,
    pub interview_mode: bool,
}

impl KnowledgeTask {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        fn conversion(
            row: &Row<'_>,
            field: &str,
            error: impl std::error::Error + Send + Sync + 'static,
        ) -> rusqlite::Error {
            rusqlite::Error::FromSqlConversionFailure(
                row.as_ref().column_index(field).unwrap_or_default(),
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        }
        Ok(Self {
            id: row.get("id")?,
            digest: row.get("digest")?,
            kind: row.get("kind")?,
            name: row.get("name")?,
            path: PathBuf::from(row.get::<_, String>("path")?),
            created: row.get("created")?,
            state: row
                .get::<_, String>("state")?
                .parse()
                .map_err(|error| conversion(row, "state", error))?,
            error: row.get("error")?,
            remote: row.get("remote")?,
            result: row.get("result")?,
            note_path: row.get("note_path")?,
            note_hash: row.get("note_hash")?,
            attempts: row.get("attempts")?,
            retry_at: row.get("retry_at")?,
            ack: row.get("ack")?,
            unlimited: row.get("unlimited")?,
            body: row.get("body")?,
            disposition: row.get("disposition")?,
            removed_at: row.get("removed_at")?,
            cancel_pending: row.get("cancel_pending")?,
            sent: row.get("sent")?,
            stage: row.get("stage")?,
            progress: row.get("progress")?,
            user_tags: serde_json::from_str(&row.get::<_, String>("user_tags")?)
                .map_err(|error| conversion(row, "user_tags", error))?,
            instructions: row.get("instructions")?,
            metadata_version: row.get("metadata_version")?,
            edited_body: row.get("edited_body")?,
            sent_version: row.get("sent_version")?,
            manual_note: row.get("manual_note")?,
            processing_mode: row.get("processing_mode")?,
            interview_mode: row.get("interview_mode")?,
        })
    }
}

#[derive(Clone, Copy)]
pub struct CaptureOptions {
    pub max_bytes: u64,
    pub delay_seconds: u64,
    pub local_only: bool,
    pub interview_mode: bool,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            max_bytes: 256 * 1024 * 1024,
            delay_seconds: 0,
            local_only: false,
            interview_mode: false,
        }
    }
}

pub struct KnowledgeStore {
    db: Connection,
    root: PathBuf,
    destination: String,
    organize: bool,
    vault_config: crate::vault::VaultConfig,
}

/// A bounded projection for scrolling. Only the current page's metadata
/// and short text excerpts are retained by the desktop UI.
pub struct CardPage {
    pub offset: usize,
    pub total: usize,
    pub cards: Vec<CardData>,
}

pub struct CardData {
    pub needs_filing: bool,
    pub id: String,
    pub kind: String,
    pub name: String,
    pub path: PathBuf,
    pub state: TaskState,
    pub error: String,
    pub disposition: String,
    pub cancel_pending: bool,
    pub user_tags: Vec<String>,
    pub title: Option<String>,
    pub ai_tags: Vec<String>,
    pub preview: String,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct CardResult {
    needs_filing: bool,
    title: Option<String>,
    tags: Vec<String>,
    summary: Option<String>,
    warning: Option<String>,
}

const FILTER: &str = "FROM tasks WHERE (disposition IN ('trash','removed'))=?3
    AND (?1 IS NULL OR kind=?1)
    AND (?2='[]' OR NOT EXISTS (
        SELECT 1 FROM json_each(?2) WHERE instr(coalesce(search_text,''),value)=0
    ))";

impl KnowledgeStore {
    pub fn set_organizer_enabled(&mut self, enabled: bool) {
        self.organize = enabled;
    }

    pub fn set_destination(&mut self, destination: String) {
        self.destination = destination;
    }

    /// Adopt old, unbound rows only on the sync connection. Never bind an
    /// outstanding server cancellation or ack to a local-only worker.
    pub fn bind_legacy_tasks(&mut self, server: bool) -> Result<(), KnowledgeError> {
        self.db.execute(
            "UPDATE tasks SET destination=? WHERE destination='' AND (sent=0 OR ?)",
            params![self.destination, server],
        )?;
        Ok(())
    }

    /// A capture may finish after the user changes provider. A mismatched
    /// source must wait for explicit submission, never follow the new worker.
    pub(super) fn hold_mismatched_sources(&mut self) -> Result<bool, KnowledgeError> {
        if self.destination.is_empty() {
            return Ok(false);
        }
        Ok(self.db.execute(
            "UPDATE tasks SET disposition='local',retry_at=0,error='',stage='',progress=-1
            WHERE disposition='active' AND destination!=? AND remote='' AND sent=0 AND result=''
            AND state IN ('queued','retry','failed')",
            [&self.destination],
        )? != 0)
    }

    pub fn set_vault_config(&mut self, vault_config: crate::vault::VaultConfig) {
        self.vault_config = vault_config;
    }

    pub fn hold_pending_while(
        &self,
        save_config: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let tx = self
            .db
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        tx.execute(
            "UPDATE tasks SET disposition='local',retry_at=0,stage='',progress=-1,reprocess_pending=0,
             state='queued',local_run='',attempts=0,error=''
             WHERE disposition='active' AND sent=0 AND remote='' AND result=''
             AND state IN ('queued','retry','local_processing','failed')",
            [],
        ).map_err(|error| error.to_string())?;
        save_config()?;
        tx.commit().map_err(|error| error.to_string())
    }
    pub fn open_queue(root: &Path) -> Result<Self, KnowledgeError> {
        let integrated_queue = root.join("queue.sqlite3");
        let legacy_rust_queue = root.join("knowledge.db");
        let database = match fs::metadata(&integrated_queue) {
            Ok(_) => integrated_queue,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && legacy_rust_queue.exists() =>
            {
                legacy_rust_queue
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => integrated_queue,
            Err(error) => return Err(error.into()),
        };
        Self::open(&database)
    }

    pub fn open(db_path: &Path) -> Result<Self, KnowledgeError> {
        let parent = db_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let mut db = Connection::open(db_path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(BASE_SCHEMA)?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS filing_rules(
            vault TEXT NOT NULL,tag TEXT NOT NULL,folder TEXT NOT NULL,PRIMARY KEY(vault,tag));
            CREATE TABLE IF NOT EXISTS vault_entries(
            vault TEXT NOT NULL, id TEXT NOT NULL, path TEXT NOT NULL, topic TEXT NOT NULL,
            keywords TEXT NOT NULL, PRIMARY KEY(vault,id));",
        )?;
        let columns = transaction
            .prepare("PRAGMA table_info(tasks)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        for &(name, definition) in MIGRATIONS {
            if !columns.contains(name) {
                transaction
                    .execute_batch(&format!("ALTER TABLE tasks ADD COLUMN {name} {definition}"))?;
            }
        }
        transaction.execute_batch("UPDATE tasks SET sent=1 WHERE remote!='' AND sent!=1;
            UPDATE tasks SET sent_version=0 WHERE sent=1 AND metadata_version=0 AND sent_version<0;
            CREATE INDEX IF NOT EXISTS tasks_created ON tasks(created DESC, id DESC);
            CREATE INDEX IF NOT EXISTS tasks_disposition_created ON tasks(disposition, created DESC, id DESC);")?;
        let pending = transaction
            .prepare("SELECT id FROM tasks WHERE search_text IS NULL")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in pending {
            let task = transaction.query_row(
                "SELECT * FROM tasks WHERE id=?",
                [&id],
                KnowledgeTask::from_row,
            )?;
            index_task(&transaction, &task)?;
        }
        transaction.commit()?;
        Ok(Self {
            db,
            destination: String::new(),
            organize: false,
            vault_config: crate::vault::VaultConfig::default(),
            root: fs::canonicalize(parent)?,
        })
    }

    pub fn get(&self, id: &str) -> Result<Option<KnowledgeTask>, KnowledgeError> {
        Ok(get_task(&self.db, id)?.map(|task| self.resolve_source(task)))
    }

    fn resolve_source(&self, mut task: KnowledgeTask) -> KnowledgeTask {
        task.path = self.source_path(task.path);
        task
    }

    fn source_path(&self, path: PathBuf) -> PathBuf {
        if let Some(filename) = path.file_name() {
            for directory in [self.root.clone(), self.root.join("files")] {
                let candidate = directory.join(filename);
                if fs::symlink_metadata(&candidate).is_ok_and(|meta| meta.is_file()) {
                    return candidate;
                }
            }
        }
        path
    }

    pub fn enqueue_text(
        &mut self,
        text: &str,
        name: Option<&str>,
        user_tags: &[String],
        instructions: &str,
    ) -> Result<KnowledgeTask, KnowledgeError> {
        self.capture_text(
            text,
            name,
            user_tags,
            instructions,
            CaptureOptions::default(),
        )
        .map(|(task, _)| task)
    }

    pub fn capture_text(
        &mut self,
        text: &str,
        name: Option<&str>,
        user_tags: &[String],
        instructions: &str,
        options: CaptureOptions,
    ) -> Result<(KnowledgeTask, bool), KnowledgeError> {
        let trimmed = text.trim();
        if trimmed.is_empty() || text.len() > 8 * 1024 * 1024 {
            return Err(KnowledgeError::InvalidInput(
                "text must be nonempty and no larger than 8 MiB",
            ));
        }
        let name = name.filter(|name| !name.trim().is_empty()).map_or_else(
            || {
                format!(
                    "{}.txt",
                    safe_name(trimmed.lines().next().unwrap_or_default(), 60)
                )
            },
            |name| safe_name(name, 72),
        );
        let kind = if !trimmed.contains('\n')
            && trimmed
                .split_once("://")
                .is_some_and(|(_, rest)| !rest.starts_with('/') && !rest.is_empty())
            && reqwest::Url::parse(trimmed)
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        {
            "url"
        } else {
            "text"
        };
        let root = self.root.clone();
        self.enqueue(
            Capture {
                kind,
                name: &name,
                extension: "txt",
                store_dir: &root,
                body: text,
                user_tags,
                instructions,
            },
            text.as_bytes(),
            options,
        )
    }

    pub fn enqueue_file(
        &mut self,
        src_path: &Path,
        store_dir: &Path,
        user_tags: &[String],
        instructions: &str,
    ) -> Result<KnowledgeTask, KnowledgeError> {
        self.capture_file_in(
            src_path,
            store_dir,
            user_tags,
            instructions,
            CaptureOptions::default(),
        )
        .map(|(task, _)| task)
    }

    pub fn capture_file(
        &mut self,
        src_path: &Path,
        options: CaptureOptions,
    ) -> Result<(KnowledgeTask, bool), KnowledgeError> {
        let root = self.root.clone();
        self.capture_file_in(src_path, &root, &[], "", options)
    }

    pub fn capture_image(
        &mut self,
        extension: &str,
        bytes: &[u8],
        options: CaptureOptions,
    ) -> Result<(KnowledgeTask, bool), KnowledgeError> {
        if bytes.is_empty() || !matches!(extension, "png" | "bmp") {
            return Err(KnowledgeError::InvalidInput("截图格式无效"));
        }
        let root = self.root.clone();
        self.enqueue(
            Capture {
                kind: "image",
                name: &format!("截图.{extension}"),
                extension,
                store_dir: &root,
                body: "",
                user_tags: &[],
                instructions: "",
            },
            bytes,
            options,
        )
    }

    fn capture_file_in(
        &mut self,
        src_path: &Path,
        store_dir: &Path,
        user_tags: &[String],
        instructions: &str,
        options: CaptureOptions,
    ) -> Result<(KnowledgeTask, bool), KnowledgeError> {
        if !fs::symlink_metadata(src_path)?.is_file() {
            return Err(KnowledgeError::UnsafePath(src_path.to_owned()));
        }
        let name = src_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| KnowledgeError::UnsafePath(src_path.to_owned()))?;
        let kind = classify_filename(name)?;
        let extension = src_path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        self.enqueue(
            Capture {
                kind: kind.as_str(),
                name,
                extension: &extension,
                store_dir,
                body: "",
                user_tags,
                instructions,
            },
            File::open(src_path)?,
            options,
        )
    }

    fn enqueue(
        &mut self,
        capture: Capture<'_>,
        mut source: impl Read,
        options: CaptureOptions,
    ) -> Result<(KnowledgeTask, bool), KnowledgeError> {
        let mut tags = capture.user_tags.to_vec();
        if options.interview_mode && !tags.iter().any(|tag| tag == "面试") {
            tags.push("面试".into());
        }
        let (tags, instructions) = validate_metadata(&tags, capture.instructions)?;
        fs::create_dir_all(capture.store_dir)?;
        let directory = fs::canonicalize(capture.store_dir)?;
        let (staged, mut output) = StagedFile::new(&directory)?;
        let mut digest = source_hasher(capture.kind);
        let mut buffer = vec![0; 64 * 1024];
        let mut size = 0;
        loop {
            let read = source.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            size += read as u64;
            if size > options.max_bytes {
                return Err(KnowledgeError::InvalidInput("文件超过配置的收集大小上限"));
            }
            digest.update(&buffer[..read]);
            output.write_all(&buffer[..read])?;
        }
        output.sync_all()?;
        drop(output);
        let digest = format!("{:x}", digest.finalize());
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(task) = transaction
            .query_row(
                "SELECT * FROM tasks WHERE digest=?",
                [&digest],
                KnowledgeTask::from_row,
            )
            .optional()?
        {
            drop(transaction);
            return Ok((self.resolve_source(task), true));
        }
        let id = Uuid::new_v4().to_string();
        let path = directory.join(format!("{id}.{}", capture.extension));
        let db_path = path
            .to_str()
            .ok_or_else(|| KnowledgeError::UnsafePath(path.clone()))?;
        let now = now();
        let disposition = if options.local_only {
            "local"
        } else {
            "active"
        };
        transaction.execute(
            "INSERT INTO tasks(id,digest,kind,name,path,created,body,retry_at,user_tags,instructions,disposition,interview_mode,destination)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![id, digest, capture.kind, capture.name, db_path, now, capture.body,
                now + options.delay_seconds as f64, tags, instructions, disposition, options.interview_mode,self.destination],
        )?;
        let task = transaction.query_row(
            "SELECT * FROM tasks WHERE id=?",
            [&id],
            KnowledgeTask::from_row,
        )?;
        index_task(&transaction, &task)?;
        staged.publish_new(&path)?;
        if let Err(error) = transaction.commit() {
            let _ = fs::remove_file(&path);
            return Err(error.into());
        }
        Ok((task, false))
    }

    pub fn list_active(
        &self,
        query: Option<&str>,
        kind_filter: Option<&str>,
    ) -> Result<Vec<KnowledgeTask>, KnowledgeError> {
        self.list_materials(query, kind_filter, false)
    }

    pub fn list_removed(&self, query: Option<&str>) -> Result<Vec<KnowledgeTask>, KnowledgeError> {
        self.list_materials(query, None, true)
    }

    pub fn card_page(
        &self,
        query: &str,
        kind: Option<&str>,
        removed: bool,
        offset: usize,
    ) -> Result<CardPage, KnowledgeError> {
        let terms = serde_json::to_string(&fold(query).split_whitespace().collect::<Vec<_>>())?;
        let filter = kind.filter(|v| !v.is_empty());
        let tx = self.db.unchecked_transaction()?;
        let total: usize = tx.query_row(
            &format!("SELECT count(*) {FILTER}"),
            params![filter, terms, removed],
            |row| row.get(0),
        )?;
        let offset = offset.min(total.saturating_sub(6).div_ceil(2) * 2);
        let mut cards = Vec::with_capacity(6);
        {
            let mut stmt = tx.prepare(&format!(
                "SELECT id,kind,name,path,state,error,disposition,
                cancel_pending,user_tags,result,substr(body,1,44),substr(edited_body,1,44)
                {FILTER} ORDER BY created DESC,id DESC LIMIT 6 OFFSET ?4"
            ))?;
            let mut rows = stmt.query(params![filter, terms, removed, offset])?;
            while let Some(row) = rows.next()? {
                let result: CardResult =
                    serde_json::from_str(row.get_ref(9)?.as_str().unwrap_or_default())
                        .unwrap_or_default();
                let kind: String = row.get(1)?;
                let path = PathBuf::from(row.get::<_, String>(3)?);
                let preview = row
                    .get::<_, Option<String>>(11)?
                    .filter(|s| !s.is_empty())
                    .or(result.summary.filter(|s| !s.is_empty()))
                    .or(result.warning)
                    .unwrap_or(row.get(10)?);
                cards.push(CardData {
                    needs_filing: result.needs_filing,
                    id: row.get(0)?,
                    path: if kind == "image" {
                        self.source_path(path)
                    } else {
                        path
                    },
                    kind,
                    name: row.get(2)?,
                    state: row.get::<_, String>(4)?.parse()?,
                    error: row.get(5)?,
                    disposition: row.get(6)?,
                    cancel_pending: row.get(7)?,
                    user_tags: serde_json::from_str(&row.get::<_, String>(8)?)?,
                    title: result.title,
                    ai_tags: result.tags,
                    preview,
                });
            }
        }
        tx.commit()?;
        Ok(CardPage {
            offset,
            total,
            cards,
        })
    }

    pub fn card_list(
        &self,
        query: &str,
        kind: Option<&str>,
        removed: bool,
        limit: usize,
    ) -> Result<CardPage, KnowledgeError> {
        let terms = serde_json::to_string(&fold(query).split_whitespace().collect::<Vec<_>>())?;
        let filter = kind.filter(|v| !v.is_empty());
        let limit = limit.clamp(1, 120);
        let tx = self.db.unchecked_transaction()?;
        let total: usize = tx.query_row(
            &format!("SELECT count(*) {FILTER}"),
            params![filter, terms, removed],
            |row| row.get(0),
        )?;
        let mut cards = Vec::with_capacity(limit.min(total));
        {
            let mut stmt = tx.prepare(&format!(
                "SELECT id,kind,name,path,state,error,disposition,
                cancel_pending,user_tags,result,substr(body,1,160),substr(edited_body,1,160)
                {FILTER} ORDER BY created DESC,id DESC LIMIT ?4"
            ))?;
            let mut rows = stmt.query(params![filter, terms, removed, limit])?;
            while let Some(row) = rows.next()? {
                let result: CardResult =
                    serde_json::from_str(row.get_ref(9)?.as_str().unwrap_or_default())
                        .unwrap_or_default();
                let kind: String = row.get(1)?;
                let path = PathBuf::from(row.get::<_, String>(3)?);
                let preview = row
                    .get::<_, Option<String>>(11)?
                    .filter(|s| !s.is_empty())
                    .or(result.summary.filter(|s| !s.is_empty()))
                    .or(result.warning)
                    .unwrap_or(row.get(10)?);
                cards.push(CardData {
                    needs_filing: result.needs_filing,
                    id: row.get(0)?,
                    path: if kind == "image" {
                        self.source_path(path)
                    } else {
                        path
                    },
                    kind,
                    name: row.get(2)?,
                    state: row.get::<_, String>(4)?.parse()?,
                    error: row.get(5)?,
                    disposition: row.get(6)?,
                    cancel_pending: row.get(7)?,
                    user_tags: serde_json::from_str(&row.get::<_, String>(8)?)?,
                    title: result.title,
                    ai_tags: result.tags,
                    preview: preview.chars().take(160).collect(),
                });
            }
        }
        tx.commit()?;
        Ok(CardPage {
            offset: 0,
            total,
            cards,
        })
    }

    fn list_materials(
        &self,
        query: Option<&str>,
        kind_filter: Option<&str>,
        removed: bool,
    ) -> Result<Vec<KnowledgeTask>, KnowledgeError> {
        let query = fold(query.unwrap_or_default());
        let terms = serde_json::to_string(&query.split_whitespace().collect::<Vec<_>>())?;
        let mut statement = self
            .db
            .prepare(&format!("SELECT * {FILTER} ORDER BY created DESC,id DESC"))?;
        let tasks = statement
            .query_map(
                params![kind_filter.filter(|kind| !kind.is_empty()), terms, removed],
                KnowledgeTask::from_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(tasks
            .into_iter()
            .map(|task| self.resolve_source(task))
            .collect())
    }

    pub fn update_metadata(
        &mut self,
        id: &str,
        user_tags: &[String],
        instructions: &str,
        edited_body: Option<&str>,
    ) -> Result<bool, KnowledgeError> {
        let (tags, instructions) = validate_metadata(user_tags, instructions)?;
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(task) = get_task(&transaction, id)? else {
            return Ok(false);
        };
        if let Some(body) = edited_body
            && (body.len() > 2 * 1024 * 1024
                || (task.kind != "text" && body.chars().count() > 6000))
        {
            return Err(KnowledgeError::InvalidInput(
                "正文或附件补充说明超过大小上限",
            ));
        }
        let body_changed = task.edited_body.as_deref() != edited_body;
        let changed = task.user_tags != serde_json::from_str::<Vec<String>>(&tags)?
            || task.instructions != instructions
            || body_changed;
        if !changed {
            return Ok(false);
        }
        let state = if task.sent
            && !task.result.is_empty()
            && task.disposition == "active"
            && matches!(task.state, TaskState::Done | TaskState::SourceOnly)
        {
            TaskState::Received
        } else {
            task.state
        };
        let payload = if body_changed && let Some(body) = edited_body {
            let target = self
                .root
                .join(format!("{}-body-{}.txt", Uuid::new_v4(), Uuid::new_v4()));
            let (staged, mut file) = StagedFile::new(&self.root)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()?;
            drop(file);
            Some((staged, target))
        } else {
            None
        };
        let updated_path = payload
            .as_ref()
            .map(|(_, path)| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        transaction.execute("UPDATE tasks SET user_tags=?, instructions=?, edited_body=?, metadata_version=metadata_version+1,
            state=?, retry_at=?, editing=0, edited_path=CASE WHEN ? THEN ? ELSE edited_path END WHERE id=?",
            params![tags, instructions, edited_body, state.as_str(), if task.sent { task.retry_at } else { now()+10.0 }, body_changed, updated_path, id])?;
        index_task(
            &transaction,
            &transaction.query_row(
                "SELECT * FROM tasks WHERE id=?",
                [id],
                KnowledgeTask::from_row,
            )?,
        )?;
        if let Some((staged, target)) = payload {
            staged.publish_new(&target)?;
            if let Err(error) = transaction.commit() {
                let _ = fs::remove_file(target);
                return Err(error.into());
            }
        } else {
            transaction.commit()?;
        }
        Ok(true)
    }

    pub fn set_deep_read(&mut self, id: &str, deep: bool) -> Result<bool, KnowledgeError> {
        let mode = if deep { "deep" } else { "index" };
        Ok(self.db.execute(
            "UPDATE tasks SET processing_mode=? WHERE id=? AND editing=0 AND sent=0 AND remote=''
             AND disposition IN ('active','local') AND cancel_pending=0 AND note_path='' AND local_run=''",
            params![mode, id],
        )? != 0)
    }

    pub fn start_capture_edit(&mut self, id: &str) -> Result<bool, KnowledgeError> {
        Ok(self.db.execute(
            "UPDATE tasks SET editing=1 WHERE id=? AND editing=0 AND sent=0 AND remote=''
             AND disposition IN ('active','local') AND cancel_pending=0 AND note_path='' AND local_run=''",
            [id],
        )? != 0)
    }

    pub fn finish_capture_edit(&mut self, id: &str) -> Result<(), KnowledgeError> {
        self.db
            .execute("UPDATE tasks SET editing=0 WHERE id=?", [id])?;
        Ok(())
    }

    /// Only the sync worker may recover claims. UI connections can open while a
    /// request is running, so recovery cannot be part of open_queue or reset_editing.
    pub fn recover_local_runs(&mut self) -> Result<usize, KnowledgeError> {
        Ok(self.db.execute(
            "UPDATE tasks SET state='queued',sent=0,sent_version=-1,local_run='',stage='',retry_at=0,
             cancel_pending=0,progress=-1 WHERE remote='' AND
             (state='local_processing' OR (state='remote' AND stage='本机 AI 整理中'))", [])?)
    }

    pub fn reset_editing(&mut self) -> Result<(), KnowledgeError> {
        self.db
            .execute("UPDATE tasks SET editing=0 WHERE editing!=0", [])?;
        Ok(())
    }

    pub fn request_retry(&mut self, id: &str, ignore_quota: bool) -> Result<bool, KnowledgeError> {
        Ok(self.db.execute(
            "UPDATE tasks SET
                destination=CASE WHEN disposition='local' THEN ? ELSE destination END,
                disposition='active',
                reprocess_pending=CASE WHEN remote!='' AND state IN ('failed','quota') AND result='' THEN 1 ELSE reprocess_pending END,
                state=CASE
                    WHEN result!='' AND state='failed' THEN 'received'
                    WHEN remote!='' AND state IN ('failed','quota') THEN state
                    ELSE 'queued'
                END,
                unlimited=CASE WHEN ? THEN 1 ELSE unlimited END,
                error='',retry_at=0,stage='',progress=-1,attempts=0
             WHERE id=? AND editing=0 AND draft='' AND cancel_pending=0
             AND ((disposition='active' AND state IN ('failed','retry','quota'))
                OR (disposition='local' AND sent=0 AND remote=''))",
            params![self.destination,ignore_quota, id],
        )? != 0)
    }

    /// Schedule a local write to a fresh path. The original remains untouched in the vault.
    pub fn request_save_copy(&mut self, id: &str) -> Result<bool, KnowledgeError> {
        let Some(task) = self.get(id)? else {
            return Ok(false);
        };
        let old = Path::new(&task.note_path);
        let parent = old.parent().unwrap_or_else(|| Path::new(""));
        let stem = old
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&task.name);
        let copy = parent.join(format!(
            "{}-另存-{}.md",
            safe_name(stem, 80),
            &Uuid::new_v4().simple().to_string()[..12]
        ));
        Ok(self.db.execute(
            "UPDATE tasks SET state='received',pending_copy_path=?,error='',retry_at=0
             WHERE id=? AND state='conflict' AND disposition='active' AND note_path=? AND result!=''
             AND editing=0 AND draft='' AND cancel_pending=0",
            params![
                copy.to_string_lossy().replace('\\', "/"),
                id,
                task.note_path
            ],
        )? != 0)
    }

    pub fn restore_local(&mut self, id: &str) -> Result<bool, KnowledgeError> {
        // An outstanding cancellation belongs to the old upload and must still be delivered.
        Ok(self.db.execute(
            "UPDATE tasks SET disposition='local', removed_at=0, reprocess_pending=0, retry_at=0
             WHERE id=? AND disposition IN ('trash','removed')",
            [id],
        )? != 0)
    }

    /// Cancelled server IDs cannot be reused. Only an explicit submission may start another upload.
    pub fn resubmit_local(&mut self, id: &str) -> Result<bool, KnowledgeError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let new_id = Uuid::new_v4().to_string();
        if tx.execute(
            "UPDATE tasks SET id=?, destination=?, disposition='active', remote='', sent=0, sent_version=-1,
             state='queued', ack=0, result='', pending_copy_path='', error='', attempts=0, retry_at=?, unlimited=0,
             stage='', progress=-1, reprocess_pending=0
             WHERE id=? AND disposition='local' AND sent=1 AND cancel_pending=0 AND editing=0 AND draft=''",
            params![new_id,self.destination,now()+10.0,id],
        )? == 0 {return Ok(false);}
        let task = tx.query_row(
            "SELECT * FROM tasks WHERE id=?",
            [new_id],
            KnowledgeTask::from_row,
        )?;
        index_task(&tx, &task)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn transition_state(
        &mut self,
        id: &str,
        state: TaskState,
        error: &str,
    ) -> Result<(), KnowledgeError> {
        self.db.execute(
            "UPDATE tasks SET state=?,error=? WHERE id=?",
            params![state.as_str(), error, id],
        )?;
        Ok(())
    }

    pub fn soft_remove(&mut self, id: &str) -> Result<(), KnowledgeError> {
        self.db.execute("UPDATE tasks SET disposition='removed', removed_at=?,local_run='',
            state=CASE WHEN state='local_processing' THEN 'queued' ELSE state END,
            cancel_pending=CASE WHEN cancel_pending!=0 OR (disposition='active' AND (sent!=0 OR remote!='')) THEN 1 ELSE 0 END,
            retry_at=0, stage='', progress=-1, reprocess_pending=0 WHERE id=? AND disposition!='removed'", params![now(), id])?;
        Ok(())
    }
}

struct Capture<'a> {
    kind: &'a str,
    name: &'a str,
    extension: &'a str,
    store_dir: &'a Path,
    body: &'a str,
    user_tags: &'a [String],
    instructions: &'a str,
}

fn now() -> f64 {
    Utc::now().timestamp_micros() as f64 / 1_000_000.0
}

fn get_task(db: &Connection, id: &str) -> Result<Option<KnowledgeTask>, KnowledgeError> {
    Ok(db
        .query_row(
            "SELECT * FROM tasks WHERE id=?",
            [id],
            KnowledgeTask::from_row,
        )
        .optional()?)
}

fn validate_metadata(
    tags: &[String],
    instructions: &str,
) -> Result<(String, String), KnowledgeError> {
    if tags.len() > 10
        || tags
            .iter()
            .any(|tag| tag.trim().is_empty() || tag.trim().chars().count() > 32)
    {
        return Err(KnowledgeError::InvalidInput(
            "use at most 10 tags, each 1–32 characters",
        ));
    }
    if instructions.chars().count() > 1000 {
        return Err(KnowledgeError::InvalidInput(
            "instructions exceed 1,000 characters",
        ));
    }
    let mut seen = HashSet::new();
    let tags: Vec<_> = tags
        .iter()
        .map(|tag| tag.trim())
        .filter(|tag| seen.insert(*tag))
        .collect();
    let instructions = instructions.trim();
    if wire_json::to_string(&json!({"tags": tags, "instructions": instructions, "version": 0}))?
        .len()
        > 4096
    {
        return Err(KnowledgeError::InvalidInput(
            "tags and instructions exceed 4,096 bytes",
        ));
    }
    Ok((wire_json::to_string(&tags)?, instructions.to_owned()))
}

fn index_task(db: &Connection, task: &KnowledgeTask) -> Result<(), KnowledgeError> {
    let result: Value = serde_json::from_str(&task.result).unwrap_or(Value::Null);
    let mut terms = vec![
        task.name.as_str(),
        &task.body,
        task.edited_body.as_deref().unwrap_or_default(),
        &task.instructions,
    ];
    terms.extend(
        [
            "title",
            "summary",
            "original",
            "purpose",
            "content_text",
            "topic",
            "category",
            "source_url",
        ]
        .iter()
        .filter_map(|field| result[*field].as_str()),
    );
    for field in ["interview_questions", "points", "tags"] {
        terms.extend(
            result[field]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        );
    }
    terms.extend(task.user_tags.iter().map(String::as_str));
    let mut seen = HashSet::new();
    let tags: Vec<_> = task
        .user_tags
        .iter()
        .map(String::as_str)
        .chain(
            result["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|tag| !tag.is_empty()),
        )
        .map(fold)
        .filter(|tag| seen.insert(tag.clone()))
        .collect();
    db.execute(
        "UPDATE tasks SET search_text=?,search_tags=? WHERE id=?",
        params![
            fold(&terms.join("\n")),
            wire_json::to_string(&tags)?,
            task.id
        ],
    )?;
    Ok(())
}
