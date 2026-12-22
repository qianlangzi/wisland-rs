use std::{fs, path::PathBuf};

use rusqlite::Connection;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    client::validate_server_url,
    interview::{clean_question, extract_interview_questions},
    obsidian::{NoteWriteResult, write_note},
    tunnel::{SshTunnel, SshTunnelConfig, build_ssh_args},
    *,
};

pub(crate) struct TempDir(pub(crate) PathBuf);

#[test]
fn validates_server_urls() {
    assert!(validate_server_url("http://localhost:8766").is_ok());
    assert!(validate_server_url("http://example.org").is_err());
    assert!(validate_server_url("https://example.org:0").is_err());
    assert!(validate_server_url("https://example.org:65536").is_err());
    assert!(validate_server_url("http://[::1]:18767").is_ok());
    assert!(validate_server_url("http://127.1").is_err());
    assert!(validate_server_url("https://example.org/?mode=index").is_err());
}

#[test]
fn builds_ssh_args_without_connecting() {
    let config = SshTunnelConfig {
        host: "example.org".into(),
        user: "deploy".into(),
        ..Default::default()
    };
    let args = build_ssh_args(&config);
    assert_eq!(args[0], "-NT");
    assert!(args.iter().any(|item| item == "StrictHostKeyChecking=yes"));
    assert_eq!(args.last().unwrap(), "deploy@example.org");
    assert_eq!(args[21], "-L");
    assert_eq!(args[22], "127.0.0.1:18767:127.0.0.1:8766");
    let parallel = SshTunnelConfig {
        remote_port: 8767,
        ..config
    };
    assert_eq!(
        build_ssh_args(&parallel)[22],
        "127.0.0.1:18767:127.0.0.1:8767"
    );
    let mut tunnel = SshTunnel::new();
    assert!(!tunnel.is_running().unwrap());
    tunnel.stop().unwrap();
}

impl TempDir {
    pub(crate) fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!("test-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn classifies_files_and_round_trips_states() {
    for (filename, expected) in [
        ("screen.TIFF", FileKind::Image),
        ("voice.opus", FileKind::Audio),
        ("clip.MKV", FileKind::Video),
        ("book.epub", FileKind::Document),
        ("config.YAML", FileKind::Text),
    ] {
        assert_eq!(classify_filename(filename).unwrap(), expected);
    }
    for filename in ["photo.png.exe", "README", ".txt", "main.rs"] {
        assert!(matches!(
            classify_filename(filename),
            Err(KnowledgeError::UnsupportedFileType(_))
        ));
    }
    for (state, key, label) in [
        (TaskState::Queued, "queued", "待上传"),
        (TaskState::Remote, "remote", "云端处理中"),
        (TaskState::Received, "received", "待写入"),
        (TaskState::Done, "done", "已入库"),
        (TaskState::SourceOnly, "source_only", "仅保存来源"),
        (TaskState::Retry, "retry", "等待重试"),
        (TaskState::Quota, "quota", "等待处理额度"),
        (TaskState::Failed, "failed", "处理失败"),
        (TaskState::Conflict, "conflict", "写入冲突"),
    ] {
        assert_eq!(state.to_string(), key);
        assert_eq!(state.label(), label);
        assert_eq!(key.parse::<TaskState>().unwrap(), state);
        assert_eq!(label.parse::<TaskState>().unwrap(), state);
    }
    assert!("bogus".parse::<TaskState>().is_err());
}

#[test]
fn store_deduplicates_and_keeps_the_original_file() {
    let directory = TempDir::new();
    let mut store = KnowledgeStore::open(&directory.0.join("knowledge.db")).unwrap();
    let text = store
        .enqueue_text("原始正文", Some("Material.txt"), &["Tag".into()], "notes")
        .unwrap();
    assert_eq!(
        text.digest,
        format!("{:x}", Sha256::digest("text\0原始正文".as_bytes()))
    );
    assert_eq!(fs::read_to_string(&text.path).unwrap(), "原始正文");
    assert_eq!(store.enqueue_text("原始正文", None, &[], "").unwrap(), text);
    assert!(store.enqueue_text(" \n ", None, &[], "").is_err());
    let stored = directory.0.join("stored");
    let first = directory.0.join("first.JPG");
    let duplicate = directory.0.join("duplicate.png");
    fs::write(&first, "原始正文").unwrap();
    fs::write(&duplicate, "原始正文").unwrap();
    let image = store.enqueue_file(&first, &stored, &[], "").unwrap();
    assert_eq!(image.kind, "image");
    assert_ne!(image.digest, text.digest);
    assert_eq!(image.path.extension().unwrap(), "jpg");
    assert_eq!(
        store.enqueue_file(&duplicate, &stored, &[], "").unwrap(),
        image
    );
    assert_eq!(fs::read(&first).unwrap(), fs::read(&image.path).unwrap());
    assert_eq!(fs::read_dir(stored).unwrap().count(), 1);
}

#[test]
fn card_pages_match_search_order_and_keep_previews_bounded() {
    let dir = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&dir.0).unwrap();
    for i in 0..11 {
        let text = format!("第{i}项 {} 末尾关键字", "内容".repeat(200));
        store
            .enqueue_text(&text, None, &["分类".into()], "")
            .unwrap();
    }
    let tasks = store.list_active(None, None).unwrap();
    for (request, offset) in [(0, 0), (2, 2), (100, 6)] {
        let page = store
            .card_page("末尾关键字 分类", Some("text"), false, request)
            .unwrap();
        assert_eq!(page.total, 11);
        assert_eq!(page.offset, offset);
        assert_eq!(
            page.cards.iter().map(|c| &c.id).collect::<Vec<_>>(),
            tasks
                .iter()
                .skip(offset)
                .take(6)
                .map(|t| &t.id)
                .collect::<Vec<_>>()
        );
        assert!(
            page.cards
                .iter()
                .all(|card| card.preview.chars().count() == 44)
        );
    }
    assert_eq!(
        store.card_page("", Some("image"), false, 0).unwrap().total,
        0
    );
    store.soft_remove(&tasks[0].id).unwrap();
    let removed = store.card_page("", None, true, 20).unwrap();
    assert_eq!((removed.offset, removed.total), (0, 1));
    assert_eq!(removed.cards[0].id, tasks[0].id);
    assert_eq!(store.card_page("", None, false, 6).unwrap().offset, 4);
}

#[test]
fn store_searches_edits_and_soft_removes() {
    let directory = TempDir::new();
    let database = directory.0.join("knowledge.db");
    let mut store = KnowledgeStore::open(&database).unwrap();
    let task = store
        .enqueue_text("Straße 进度 100%", None, &[" OLD ".into()], "first")
        .unwrap();
    assert_eq!(
        store
            .list_active(Some("STRASSE 进度 %"), Some("text"))
            .unwrap(),
        std::slice::from_ref(&task)
    );
    assert!(
        store
            .list_active(Some("STRASSE missing"), None)
            .unwrap()
            .is_empty()
    );
    assert!(store.list_active(None, Some("image")).unwrap().is_empty());
    assert!(
        store
            .update_metadata(&task.id, &["New".into()], " updated ", Some("后续正文"))
            .unwrap()
    );
    assert!(
        !store
            .update_metadata(&task.id, &["New".into()], "updated", Some("后续正文"))
            .unwrap()
    );
    assert!(!store.update_metadata("missing", &[], "", None).unwrap());
    let updated = store.get(&task.id).unwrap().unwrap();
    assert_eq!(updated.metadata_version, 1);
    assert_eq!(updated.edited_body.as_deref(), Some("后续正文"));
    assert_eq!(
        store
            .list_active(Some("new 后续正文 updated"), None)
            .unwrap(),
        [updated]
    );
    assert!(store.list_active(Some("old"), None).unwrap().is_empty());
    for (state, error) in [
        (TaskState::Remote, ""),
        (TaskState::Retry, "offline"),
        (TaskState::Received, ""),
        (TaskState::Done, ""),
    ] {
        store.transition_state(&task.id, state, error).unwrap();
        let row = store.get(&task.id).unwrap().unwrap();
        assert_eq!((row.state, row.error.as_str()), (state, error));
    }
    Connection::open(&database)
        .unwrap()
        .execute("UPDATE tasks SET sent=1,result='{}' WHERE id=?", [&task.id])
        .unwrap();
    assert!(store.update_metadata(&task.id, &[], "", None).unwrap());
    assert_eq!(
        store.get(&task.id).unwrap().unwrap().state,
        TaskState::Received
    );
    store.soft_remove(&task.id).unwrap();
    assert!(store.list_active(None, None).unwrap().is_empty());
    let removed = store.get(&task.id).unwrap().unwrap();
    assert_eq!(removed.disposition, "removed");
    assert!(removed.removed_at > 0.0 && removed.cancel_pending && removed.path.is_file());
}

#[test]
fn conflict_needs_an_explicit_copy_and_keeps_manual_edits() {
    let temp = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
    let vault = temp.0.join("vault");
    fs::create_dir_all(vault.join(".obsidian")).unwrap();
    let task = store.enqueue_text("原始材料", None, &[], "").unwrap();
    let db = Connection::open(temp.0.join("queue.sqlite3")).unwrap();
    db.execute(
        "UPDATE tasks SET state='received',sent=1,result=? WHERE id=?",
        [
            r#"{"title":"测试","summary":"摘要","status":"processed"}"#,
            &task.id,
        ],
    )
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let publish = |store: &mut KnowledgeStore| {
        assert!(
            runtime
                .block_on(store.sync_step(None, Some(&vault)))
                .unwrap()
        )
    };
    publish(&mut store);
    let original = store.get(&task.id).unwrap().unwrap();
    let path = vault.join(&original.note_path);
    fs::write(&path, "用户改写的内容").unwrap();
    store
        .transition_state(&task.id, TaskState::Received, "")
        .unwrap();
    publish(&mut store);
    assert_eq!(
        store.get(&task.id).unwrap().unwrap().state,
        TaskState::Conflict
    );
    assert!(!store.request_retry(&task.id, false).unwrap());
    assert!(store.request_save_copy(&task.id).unwrap());
    assert!(!store.request_save_copy(&task.id).unwrap());
    // A missing vault during a queued copy must not break the link to the existing note.
    assert!(
        runtime
            .block_on(store.sync_step(None, Some(&temp.0.join("missing-vault"))))
            .unwrap()
    );
    let failed = store.get(&task.id).unwrap().unwrap();
    assert_eq!(failed.state, TaskState::Failed);
    assert_eq!(failed.note_path, original.note_path);
    assert_eq!(failed.note_hash, original.note_hash);
    assert!(store.request_retry(&task.id, false).unwrap());
    publish(&mut store);
    let copy = store.get(&task.id).unwrap().unwrap();
    assert_eq!(copy.state, TaskState::Done);
    assert_ne!(copy.note_path, original.note_path);
    assert!(
        fs::read_to_string(vault.join(copy.note_path))
            .unwrap()
            .contains("摘要")
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "用户改写的内容");
    assert_eq!(
        fs::read_dir(vault.join("05 Resources/Attachments"))
            .unwrap()
            .count(),
        1
    );
}

#[tokio::test]
async fn trash_restores_locally_and_only_explicit_resubmission_replaces_cancelled_id() {
    let temp = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
    let db = Connection::open(temp.0.join("queue.sqlite3")).unwrap();
    let old = store
        .enqueue_text("此前已发送 Rust", None, &[], "")
        .unwrap();
    let new = store.enqueue_text("仅本机 Rust", None, &[], "").unwrap();
    db.execute(
        "UPDATE tasks SET remote=id,sent=1,ack=1,state='done' WHERE id=?",
        [&old.id],
    )
    .unwrap();
    store.soft_remove(&old.id).unwrap();
    db.execute("UPDATE tasks SET disposition='trash' WHERE id=?", [&new.id])
        .unwrap();
    assert!(store.list_active(None, None).unwrap().is_empty());
    assert_eq!(store.list_removed(Some("rust")).unwrap().len(), 2);
    assert_eq!(store.list_removed(Some("此前 rust")).unwrap()[0].id, old.id);
    for task in [&old, &new] {
        assert!(store.restore_local(&task.id).unwrap());
        assert!(!store.restore_local(&task.id).unwrap());
        let restored = store.get(&task.id).unwrap().unwrap();
        assert_eq!(restored.disposition, "local");
        assert_eq!(restored.removed_at, 0.);
        assert_eq!(fs::read_to_string(restored.path).unwrap(), task.body);
    }
    assert!(store.list_removed(None).unwrap().is_empty());
    assert!(!store.resubmit_local(&old.id).unwrap());
    assert!(!store.resubmit_local(&new.id).unwrap());
    db.execute("UPDATE tasks SET cancel_pending=0 WHERE id=?", [&old.id])
        .unwrap();
    let client = crate::client::KnowledgeHttpClient::new("http://127.0.0.1:1", "test").unwrap();
    assert!(!store.sync_step(Some(&client), None).await.unwrap());
    assert!(store.resubmit_local(&old.id).unwrap());
    assert!(store.get(&old.id).unwrap().is_none());
    let queued = store
        .list_active(Some("此前"), None)
        .unwrap()
        .pop()
        .unwrap();
    assert_ne!(queued.id, old.id);
    assert_eq!(queued.path, old.path);
    assert_eq!(queued.state, TaskState::Queued);
    assert!(!queued.ack && !queued.sent && queued.remote.is_empty());
}

#[test]
fn local_submission_never_bypasses_a_saved_draft() {
    let temp = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
    let (task, _) = store
        .capture_text(
            "仅本机",
            None,
            &[],
            "",
            CaptureOptions {
                local_only: true,
                ..Default::default()
            },
        )
        .unwrap();
    Connection::open(temp.0.join("queue.sqlite3"))
        .unwrap()
        .execute(
            "UPDATE tasks SET draft='尚未保存的内容' WHERE id=?",
            [&task.id],
        )
        .unwrap();
    assert!(!store.request_retry(&task.id, false).unwrap());
}

#[test]
fn migrates_legacy_schema_and_indexes_existing_rows() {
    let directory = TempDir::new();
    let database = directory.0.join("knowledge.db");
    let legacy = Connection::open(&database).unwrap();
    legacy.execute_batch(r#"CREATE TABLE tasks (id TEXT PRIMARY KEY,digest TEXT UNIQUE,kind TEXT,name TEXT,path TEXT,
        created REAL,state TEXT DEFAULT 'queued',error TEXT DEFAULT '',remote TEXT DEFAULT '',result TEXT DEFAULT '',
        note_path TEXT DEFAULT '',note_hash TEXT DEFAULT '',attempts INTEGER DEFAULT 0,retry_at REAL DEFAULT 0,
        ack INTEGER DEFAULT 0,unlimited INTEGER DEFAULT 0);
        INSERT INTO tasks (id,digest,kind,name,path,created,state,remote,result)
        VALUES ('legacy','digest','url','Legacy capture','legacy.txt',4.25,'uploading','remote-id',
        '{"summary":"原有内容","tags":["Existing"]}');"#).unwrap();
    drop(legacy);
    for _ in 0..2 {
        let store = KnowledgeStore::open(&database).unwrap();
        let rows = store
            .list_active(Some("原有内容 existing"), Some("url"))
            .unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.id, "legacy");
        assert_eq!(row.state, TaskState::Uploading);
        assert_eq!(row.remote, "remote-id");
        assert_eq!(row.body, "");
        assert!(row.sent);
        assert_eq!(row.sent_version, 0);
        assert_eq!(row.edited_body, None);
    }
    let legacy = Connection::open(database).unwrap();
    let indexed: (String, String, String) = legacy
        .query_row(
            "SELECT search_tags,draft,edited_path FROM tasks WHERE id='legacy'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(indexed, (r#"["existing"]"#.into(), "".into(), "".into()));
}

#[test]
fn interview_cleans_prefixes_and_filters_batch() {
    assert_eq!(
        clean_question(" ** 面试官问：\t1、解释\n生命周期？ ** "),
        "解释 生命周期？"
    );
    assert_eq!(clean_question("3.14 的含义？"), "3.14 的含义？");
    assert_eq!(clean_question("1. 2）题目"), "2）题目");
    let points = [
        r#" 【面试题目】["原题一？","原题二？",null,"编造问题？"] "#,
        "【面经题目】2、原题一?",
        "【常见题目】面试官：原题二",
        "【面试题目】bad JSON",
        " 原始要点 ",
    ]
    .map(String::from);
    let (questions, visible) = extract_interview_questions("text", "原题一？\n 原题二？", &points);
    assert_eq!(questions, ["原题一？", "原题二？"]);
    assert_eq!(visible, [" 原始要点 "]);
    assert_eq!(
        extract_interview_questions("image", "", &points).0,
        ["原题一？", "原题二？", "编造问题？"]
    );
    assert!(INTERVIEW_PROMPT.contains("【面试题目】[]"));
    assert_eq!(INTERVIEW_FOLDER, "面试准备/面试题目");
    let points = [r#"【面试题目】["ﬃ?","FFI？","Ꭰ?","ꭰ？"]"#.to_owned()];
    assert_eq!(
        extract_interview_questions("image", "", &points).0,
        ["ﬃ?", "Ꭰ?"]
    );
}

#[test]
fn obsidian_writes_source_and_detects_external_edits() {
    let directory = TempDir::new();
    let mut store = KnowledgeStore::open(&directory.0.join("knowledge.db")).unwrap();
    let vault = directory.0.join("vault");
    fs::create_dir_all(vault.join(".obsidian")).unwrap();
    let mut task = store
        .enqueue_text("原件", None, &["my/tag".into()], "我的说明")
        .unwrap();
    let folder = "05 Resources/灵动岛收集";
    let NoteWriteResult::Written {
        note_path,
        note_hash,
    } = write_note(&vault, &task, "CON", "摘要正文", &["重点".into()], folder).unwrap()
    else {
        panic!("first write conflicted")
    };
    let path = vault.join(&note_path);
    assert_eq!(path.file_name().unwrap(), "收集资料_CON.md");
    let markdown = fs::read_to_string(&path).unwrap();
    assert!(markdown.starts_with("---\ntype: \"resource\"\nsource: \"wisland\"\n"));
    assert!(markdown.contains(&format!("task_id: \"{}\"", task.id)));
    for expected in [
        "created: ",
        "tags: [\"my/tag\"]",
        "## 摘要\n\n摘要正文",
        "## 关键点\n\n- 重点",
        "[[05 Resources/Attachments/CON-原始材料.txt]]",
    ] {
        assert!(markdown.contains(expected), "missing {expected}");
    }
    assert_eq!(
        fs::read_to_string(vault.join("05 Resources/Attachments/CON-原始材料.txt")).unwrap(),
        "原件"
    );
    assert_eq!(
        note_hash,
        format!("{:x}", Sha256::digest(markdown.as_bytes()))
    );
    task.note_path = note_path;
    task.note_hash = note_hash;
    let NoteWriteResult::Written { note_hash, .. } =
        write_note(&vault, &task, "CON", "新摘要", &[], folder).unwrap()
    else {
        panic!("known hash should permit revision")
    };
    task.note_hash = note_hash;
    fs::write(&path, "user changes").unwrap();
    assert_eq!(
        write_note(&vault, &task, "CON", "other summary", &[], folder).unwrap(),
        NoteWriteResult::Conflict
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "user changes");
    assert_eq!(fs::read_to_string(task.path).unwrap(), "原件");
}

#[test]
fn obsidian_preserves_unrelated_notes_and_rejects_escaping_paths() {
    let directory = TempDir::new();
    let mut store = KnowledgeStore::open(&directory.0.join("knowledge.db")).unwrap();
    let vault = directory.0.join("vault");
    fs::create_dir_all(vault.join(".obsidian")).unwrap();
    fs::write(vault.join("Existing.md"), "Unmanaged note").unwrap();
    let task = store.enqueue_text("capture", None, &[], "").unwrap();
    assert!(matches!(
        write_note(&vault, &task, "Existing", "", &[], "../outside"),
        Err(KnowledgeError::UnsafePath(_))
    ));
    assert!(!directory.0.join("outside").exists());
    assert!(
        matches!(write_note(&vault, &task, "Existing", "", &[], "").unwrap(), NoteWriteResult::Written { note_path, .. } if note_path == "Existing-2.md")
    );
    assert_eq!(
        fs::read_to_string(vault.join("Existing.md")).unwrap(),
        "Unmanaged note"
    );
}

#[test]
fn opens_integrated_queue_and_prefers_copied_attachments() {
    use crate::CaptureOptions;
    let original = TempDir::new();
    let copied = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&original.0).unwrap();
    let (material, duplicate) = store
        .capture_text(
            "原始材料",
            None,
            &[],
            "",
            CaptureOptions {
                max_bytes: 128,
                delay_seconds: 30,
                local_only: true,
                interview_mode: true,
            },
        )
        .unwrap();
    assert!(!duplicate);
    assert_eq!(material.disposition, "local");
    assert!(material.interview_mode);
    assert_eq!(material.user_tags, ["面试"]);
    assert_eq!(material.retry_at, material.created + 30.0);
    assert!(
        store
            .capture_text("原始材料", None, &[], "", CaptureOptions::default())
            .unwrap()
            .1
    );
    assert!(
        store
            .capture_text(
                "太大",
                None,
                &[],
                "",
                CaptureOptions {
                    max_bytes: 1,
                    ..Default::default()
                }
            )
            .is_err()
    );
    drop(store);
    fs::copy(
        original.0.join("queue.sqlite3"),
        copied.0.join("queue.sqlite3"),
    )
    .unwrap();
    let filename = material.path.file_name().unwrap();
    fs::copy(&material.path, copied.0.join(filename)).unwrap();

    let migrated = KnowledgeStore::open_queue(&copied.0).unwrap();
    let copied_material = migrated.get(&material.id).unwrap().unwrap();
    assert_eq!(
        copied_material.path,
        fs::canonicalize(&copied.0).unwrap().join(filename)
    );
    assert_eq!(
        fs::read_to_string(copied_material.path).unwrap(),
        "原始材料"
    );
    assert!(!copied.0.join("knowledge.db").exists());

    let fallback = TempDir::new();
    let mut old = KnowledgeStore::open(&fallback.0.join("knowledge.db")).unwrap();
    let task = old.enqueue_text("早期 Rust 任务", None, &[], "").unwrap();
    drop(old);
    assert!(
        KnowledgeStore::open_queue(&fallback.0)
            .unwrap()
            .get(&task.id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn edits_and_requeues_a_local_capture_without_overwriting_the_source() {
    let directory = TempDir::new();
    let database = directory.0.join("queue.sqlite3");
    let mut store = KnowledgeStore::open_queue(&directory.0).unwrap();
    let (task, _) = store
        .capture_text(
            "原件",
            None,
            &[],
            "",
            crate::CaptureOptions {
                local_only: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(store.start_capture_edit(&task.id).unwrap());
    assert!(!store.request_retry(&task.id, false).unwrap());
    assert!(
        store
            .update_metadata(&task.id, &["Rust".into()], "", Some("更新的正文"))
            .unwrap()
    );
    store.finish_capture_edit(&task.id).unwrap();
    assert!(store.request_retry(&task.id, false).unwrap());
    let updated = store.get(&task.id).unwrap().unwrap();
    assert_eq!(updated.disposition, "active");
    assert_eq!(updated.state, TaskState::Queued);
    assert_eq!(fs::read_to_string(updated.path).unwrap(), "原件");
    let connection = rusqlite::Connection::open(database).unwrap();
    let edited_path: String = connection
        .query_row(
            "SELECT edited_path FROM tasks WHERE id=?",
            [&task.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fs::read_to_string(edited_path).unwrap(), "更新的正文");
}

#[tokio::test]
async fn syncs_only_active_captures_and_acks_after_writing_a_note() {
    use crate::{CaptureOptions, client::KnowledgeHttpClient};
    use serde_json::json;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    let temp = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
    let (local, _) = store
        .capture_text(
            "仅本地",
            None,
            &[],
            "",
            CaptureOptions {
                local_only: true,
                ..Default::default()
            },
        )
        .unwrap();
    let queued = store.enqueue_text("需要整理", None, &[], "").unwrap();
    let vault = temp.0.join("vault");
    fs::create_dir_all(vault.join(".obsidian")).unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let id = queued.id.clone();
    let server = std::thread::spawn(move || {
        let routes = [
            (format!("POST /v1/tasks/{id}?"), json!({"id": id})),
            (
                format!("GET /v1/tasks/{id} "),
                json!({
                    "id":id,"state":"ready","result":{"status":"processed","title":"已整理","summary":"摘要",
                        "index_only":true,"category":"技术开发","tags":["Rust"],"points":["要点"]}
                }),
            ),
            (format!("POST /v1/tasks/{id}/ack "), json!({"ok":true})),
        ];
        for (prefix, response) in routes {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            assert!(request.starts_with(&prefix), "{request}");
            let mut bytes = 0;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header.trim_end().is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    bytes = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; bytes];
            reader.read_exact(&mut body).unwrap();
            if bytes > 0 {
                assert_eq!(body, "需要整理".as_bytes());
            }
            let response = response.to_string();
            write!(&mut stream, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", response.len(), response).unwrap();
        }
    });
    let client = KnowledgeHttpClient::new(&format!("http://127.0.0.1:{port}"), "test").unwrap();
    for state in [
        TaskState::Remote,
        TaskState::Received,
        TaskState::Done,
        TaskState::Done,
    ] {
        assert!(store.sync_step(Some(&client), Some(&vault)).await.unwrap());
        assert_eq!(store.get(&queued.id).unwrap().unwrap().state, state);
    }
    let done = store.get(&queued.id).unwrap().unwrap();
    assert!(done.ack);
    assert!(done.note_path.starts_with("05 Resources/技术开发/"));
    assert!(
        fs::read_to_string(vault.join(done.note_path))
            .unwrap()
            .contains("摘要")
    );
    let local = store.get(&local.id).unwrap().unwrap();
    assert!(!local.sent);
    assert!(!store.sync_step(Some(&client), Some(&vault)).await.unwrap());
    server.join().unwrap();
}

#[tokio::test]
async fn plain_directory_writes_relative_markdown_links_and_local_archive() {
    let temp = TempDir::new();
    let plain_dir = temp.0.join("notes");
    fs::create_dir_all(&plain_dir).unwrap();
    let mut store = KnowledgeStore::open_queue(&temp.0.join("queue")).unwrap();
    store.set_organizer_enabled(true);
    store.set_vault_config(VaultConfig {
        preset: LayoutPreset::Simple,
        profile: "academic".into(),
        categories: Vec::new(),
        custom_prompt: String::new(),
        options: Default::default(),
    });
    let task = store
        .enqueue_text("线性代数讲义内容", Some("linear.txt"), &["数学".into()], "")
        .unwrap();
    assert!(
        store
            .sync_step_local(None, Some(&plain_dir), true)
            .await
            .unwrap()
    );
    let saved = store.get(&task.id).unwrap().unwrap();
    assert_eq!(saved.state, TaskState::SourceOnly);
    assert_eq!(saved.note_path, "Wisland/收件箱/linear.md");
    let body = fs::read_to_string(plain_dir.join(&saved.note_path)).unwrap();
    assert!(body.contains("[知识总索引](../总索引.md)"), "{body}");
    assert!(body.contains("](../附件/linear-原始材料.txt)"), "{body}");
    assert!(!body.contains("[["), "{body}");
    assert!(!body.contains("AI 整理草稿"), "{body}");
    let index = fs::read_to_string(plain_dir.join("Wisland/总索引.md")).unwrap();
    assert!(index.contains("[linear](收件箱/linear.md)"), "{index}");
    assert!(!index.contains("[["), "{index}");
}

#[test]
fn layout_presets_scan_existing_folders_and_route_without_hardcoded_para() {
    use serde_json::json;

    let temp = TempDir::new();
    let dir = temp.0.join("my-kb");
    fs::create_dir_all(dir.join("论文")).unwrap();
    fs::create_dir_all(dir.join("实验记录")).unwrap();
    fs::create_dir_all(dir.join(".obsidian")).unwrap();
    fs::create_dir_all(dir.join("Wisland")).unwrap();
    fs::create_dir_all(dir.join("Attachments")).unwrap();

    let mut store = KnowledgeStore::open_queue(&temp.0.join("queue")).unwrap();
    let task = store.enqueue_text("sample", None, &[], "").unwrap();

    let mut existing = VaultConfig {
        preset: LayoutPreset::Existing,
        profile: "general".into(),
        categories: Vec::new(),
        custom_prompt: String::new(),
        options: Default::default(),
    };
    assert!(existing.effective_categories(Some(&dir)).is_empty());
    existing.options.folders = vault::scan_existing_categories(&dir);
    let scanned = existing.effective_categories(Some(&dir));
    assert_eq!(scanned, vec!["实验记录", "论文"]);
    assert_eq!(
        existing.note_folder(
            &task,
            &json!({"status":"processed","category":"论文","index_only":true}),
            Some(&dir)
        ),
        "论文"
    );
    assert_eq!(
        existing.note_folder(
            &task,
            &json!({"status":"processed","category":"未建目录","index_only":true}),
            Some(&dir)
        ),
        "Wisland/收件箱"
    );
    let custom = VaultConfig {
        categories: vec!["未建目录".into()],
        ..existing.clone()
    };
    assert_eq!(
        custom.note_folder(
            &task,
            &json!({"status":"processed","category":"未建目录"}),
            Some(&dir)
        ),
        "Wisland/收件箱"
    );

    let simple = VaultConfig {
        preset: LayoutPreset::Simple,
        categories: vec!["论文".into()],
        ..existing.clone()
    };
    assert_eq!(
        simple.note_folder(
            &task,
            &json!({"status":"processed","category":"论文","index_only":true}),
            Some(&dir)
        ),
        "Wisland/论文"
    );

    let flat = VaultConfig {
        preset: LayoutPreset::Flat,
        ..existing
    };
    assert_eq!(
        flat.note_folder(
            &task,
            &json!({"status":"processed","category":"论文","index_only":true}),
            Some(&dir)
        ),
        ""
    );
    assert_eq!(flat.attachment_folder(), "Attachments");
    assert_eq!(flat.index_path(), "Wisland 索引.md");

    assert_eq!(
        LayoutPreset::from_config("", Some(&dir)),
        LayoutPreset::Simple
    );
    fs::create_dir_all(dir.join("05 Resources")).unwrap();
    assert_eq!(
        LayoutPreset::from_config("", Some(&dir)),
        LayoutPreset::Para
    );
}

#[tokio::test]
async fn direct_interruption_and_removal_never_need_server_cancellation() {
    let temp = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
    let task = store.enqueue_text("demo", None, &[], "").unwrap();
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model = pipeline::model::LlmModel::new(
        &format!("http://{}", socket.local_addr().unwrap()),
        "",
        "demo",
        None,
        Default::default(),
    )
    .unwrap();
    tokio::select! {
        _ = store.sync_step_local(Some(&model),None,false) => panic!("unexpected response"),
        conn = socket.accept() => { conn.unwrap(); }
        _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => panic!("no connection"),
    }
    drop(store);
    let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
    assert_eq!(store.recover_local_runs().unwrap(), 1);
    let t = store.get(&task.id).unwrap().unwrap();
    assert_eq!(t.state, TaskState::Queued);
    assert!(!t.sent);
    store.soft_remove(&t.id).unwrap();
    store.restore_local(&t.id).unwrap();
    assert!(!store.get(&t.id).unwrap().unwrap().cancel_pending);
    assert!(store.request_retry(&t.id, false).unwrap());
}

#[tokio::test]
async fn late_capture_waits_for_explicit_submission_after_destination_change() {
    let temp = TempDir::new();
    let mut worker = KnowledgeStore::open_queue(&temp.0).unwrap();
    let mut capture = KnowledgeStore::open_queue(&temp.0).unwrap();
    capture.set_destination("previous".into());
    worker.set_destination("new".into());
    worker.bind_legacy_tasks(false).unwrap();
    let task = capture.enqueue_text("late", None, &[], "").unwrap();
    let vault = temp.0.join("notes");
    fs::create_dir(&vault).unwrap();
    worker
        .sync_step_local(None, Some(&vault), true)
        .await
        .unwrap();
    let held = worker.get(&task.id).unwrap().unwrap();
    assert_eq!(held.disposition, "local");
    assert!(held.note_path.is_empty());
    assert!(worker.request_retry(&task.id, false).unwrap());
    worker
        .sync_step_local(None, Some(&vault), true)
        .await
        .unwrap();
    assert_eq!(
        worker.get(&task.id).unwrap().unwrap().state,
        TaskState::SourceOnly
    );
    worker.hold_pending_while(|| Ok(())).unwrap();
    assert_eq!(worker.get(&task.id).unwrap().unwrap().disposition, "active");
}

#[tokio::test]
async fn cancelled_direct_request_cannot_resurrect_a_restored_task() {
    let temp = TempDir::new();
    let mut worker = KnowledgeStore::open_queue(&temp.0).unwrap();
    let mut ui = KnowledgeStore::open_queue(&temp.0).unwrap();
    let task = worker.enqueue_text("demo", None, &[], "").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model = pipeline::model::LlmModel::new(
        &format!("http://{}", listener.local_addr().unwrap()),
        "",
        "demo",
        None,
        Default::default(),
    )
    .unwrap();
    let cancel = async {
        let (socket, _) = listener.accept().await.unwrap();
        assert_eq!(
            ui.get(&task.id).unwrap().unwrap().state,
            TaskState::LocalProcessing
        );
        assert!(!ui.start_capture_edit(&task.id).unwrap());
        ui.soft_remove(&task.id).unwrap();
        ui.restore_local(&task.id).unwrap();
        assert!(ui.request_retry(&task.id, false).unwrap());
        drop(socket);
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(worker.sync_step_local(Some(&model), None, false), cancel);
        result.unwrap();
    })
    .await
    .unwrap();
    let restored = ui.get(&task.id).unwrap().unwrap();
    assert!(!restored.cancel_pending && restored.error.is_empty());
    assert_eq!(restored.state, TaskState::Queued);
}

#[tokio::test]
async fn a_server_change_does_not_reroute_unconfirmed_uploads_or_cancellations() {
    let temp = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
    store.set_destination("first".into());
    let a = store.enqueue_text("original", None, &[], "").unwrap();
    let b = store.enqueue_text("cancel", None, &[], "").unwrap();
    let db = Connection::open(temp.0.join("queue.sqlite3")).unwrap();
    db.execute("UPDATE tasks SET sent=1,sent_version=0,state='retry'", [])
        .unwrap();
    store.soft_remove(&b.id).unwrap();
    store.set_destination("second".into());
    store.bind_legacy_tasks(true).unwrap();
    let client = crate::client::KnowledgeHttpClient::new("http://127.0.0.1:1", "test").unwrap();
    assert!(!store.sync_step(Some(&client), None).await.unwrap());
    assert_eq!(store.get(&a.id).unwrap().unwrap().attempts, 0);
    let cancelled = store.get(&b.id).unwrap().unwrap();
    assert!(cancelled.cancel_pending && cancelled.error.is_empty());
}

#[tokio::test]
async fn local_index_and_references_encode_special_file_names() {
    let temp = TempDir::new();
    let mut store = KnowledgeStore::open_queue(&temp.0).unwrap();
    let vault = temp.0.join("plain");
    fs::create_dir(&vault).unwrap();
    store.set_organizer_enabled(true);
    store.set_vault_config(VaultConfig {
        preset: LayoutPreset::Flat,
        ..Default::default()
    });
    for name in ["A (10%).txt", "B.txt"] {
        store
            .enqueue_text(name, Some(name), &["共同主题".into()], "")
            .unwrap();
        assert!(
            store
                .sync_step_local(None, Some(&vault), true)
                .await
                .unwrap()
        );
    }
    for file in ["B.md", "Wisland 索引.md"] {
        let md = fs::read_to_string(vault.join(file)).unwrap();
        assert!(md.contains("](A%20%2810%25%29.md)"), "{md}");
    }
}

#[test]
fn classification_is_limited_to_selected_existing_paths() {
    use pipeline::taxonomy::{classify, resolve_categories};
    use serde_json::json;
    let temp = TempDir::new();
    let dir = temp.0.join("vault");
    for name in [
        "学习/编程/Rust",
        "工作/编程/Rust",
        "私人",
        "Templates",
        ".obsidian",
    ] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    let discovered = vault::scan_existing_categories(&dir);
    assert!(discovered.contains(&"学习/编程/Rust".into()));
    assert!(!discovered.contains(&"Templates".into()));
    let mut cfg = VaultConfig {
        preset: LayoutPreset::Existing,
        ..Default::default()
    };
    cfg.options.folders = vec![
        "学习/编程/Rust".into(),
        "工作/编程/Rust".into(),
        "../private".into(),
    ];
    let allowed = cfg.effective_categories(Some(&dir));
    assert_eq!(allowed, ["学习/编程/Rust", "工作/编程/Rust"]);
    assert_eq!(resolve_categories(&json!({"categories":allowed})), allowed);
    let mut store = KnowledgeStore::open_queue(&temp.0.join("queue")).unwrap();
    let t = store.enqueue_text("test", None, &[], "").unwrap();
    for (id, expected) in [
        (1, "学习/编程/Rust"),
        (2, "工作/编程/Rust"),
        (0, "Wisland/收件箱"),
        (3, "Wisland/收件箱"),
    ] {
        let (category, _) = classify(&json!({"category_id":id,"category":"私人"}), &allowed);
        assert_eq!(
            cfg.note_folder(
                &t,
                &json!({"status":"processed","category":category}),
                Some(&dir)
            ),
            expected
        );
    }
    fs::remove_dir(dir.join("学习/编程/Rust")).unwrap();
    assert_eq!(
        cfg.note_folder(
            &t,
            &json!({"status":"processed","category":"学习/编程/Rust"}),
            Some(&dir)
        ),
        "Wisland/收件箱"
    );
    cfg.preset = LayoutPreset::Inbox;
    cfg.options.inbox = "我的收件箱".into();
    assert_eq!(
        cfg.note_folder(
            &t,
            &json!({"status":"processed","category":"私人"}),
            Some(&dir)
        ),
        "我的收件箱"
    );
    assert!(cfg.effective_categories(Some(&dir)).is_empty());
}

#[tokio::test]
async fn manual_filing_respects_conflicts_rebases_links_and_learns_only_with_consent() {
    let temp = TempDir::new();
    let dir = temp.0.join("vault");
    let mut store = KnowledgeStore::open_queue(&temp.0.join("queue")).unwrap();
    fs::create_dir_all(dir.join("学习/编程/Rust")).unwrap();
    let mut cfg = VaultConfig {
        preset: LayoutPreset::Existing,
        ..Default::default()
    };
    let target = "学习/编程/Rust";
    cfg.options.folders = vec![target.into()];
    cfg.options.inbox = "00-收件箱".into();
    cfg.options.attachments = "99-附件".into();
    cfg.options.index = "索引/我的索引.md".into();
    store.set_organizer_enabled(true);
    for (n, expected) in [(1, false), (2, false), (3, true), (4, false)] {
        cfg.options.remember = n != 1;
        if n == 4 {
            store.clear_filing_rules(&dir).unwrap();
        }
        store.set_vault_config(cfg.clone());
        let task = store
            .enqueue_text(
                &format!("source {n}"),
                Some(&format!("sample{n}.txt")),
                &["Rust".into()],
                "",
            )
            .unwrap();
        store.sync_step_local(None, Some(&dir), true).await.unwrap();
        let t = store.get(&task.id).unwrap().unwrap();
        assert_eq!(t.note_path.starts_with(target), expected);
        if n < 3 {
            assert!(store.file_note(&dir, &task.id, "私人").is_err());
            let dest = dir.join(target).join(format!("sample{n}.md"));
            fs::write(&dest, "已有笔记").unwrap();
            assert!(store.file_note(&dir, &task.id, target).is_err());
            assert_eq!(fs::read_to_string(&dest).unwrap(), "已有笔记");
            fs::remove_file(dest).unwrap();
            store.file_note(&dir, &task.id, target).unwrap();
            assert!(!dir.join(&t.note_path).exists());
            let path = format!("{target}/sample{n}.md");
            let note = fs::read_to_string(dir.join(&path)).unwrap();
            assert!(note.contains("../../../99-附件/"), "{note}");
            assert!(note.contains("category: \"学习/编程/Rust\""));
            assert!(
                fs::read_to_string(dir.join("索引/我的索引.md"))
                    .unwrap()
                    .contains(&path)
            );
        } else if n == 4 {
            let old = dir.join(&t.note_path);
            fs::write(&old, "用户编辑").unwrap();
            assert!(store.file_note(&dir, &task.id, target).is_err());
            assert_eq!(fs::read_to_string(&old).unwrap(), "用户编辑");
        }
    }
}

#[tokio::test]
async fn template_and_local_history_are_scoped_and_never_edit_old_notes() {
    let temp = TempDir::new();
    let dir = temp.0.join("vault");
    for name in [".obsidian", "学习/Rust", "私人", "Templates"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    fs::write(dir.join("学习/Rust/Rust 手册.md"), "私人正文").unwrap();
    fs::write(dir.join("私人/Rust 日记.md"), "日记").unwrap();
    fs::write(
        dir.join("Templates/草稿.md"),
        "---\ntags: {{tags}}\ncreated: {{date}}\n---\n# {{title}}\n{{original}}\n{{attachment}}",
    )
    .unwrap();
    let mut store = KnowledgeStore::open_queue(&temp.0.join("queue")).unwrap();
    let mut cfg = VaultConfig {
        preset: LayoutPreset::Existing,
        ..Default::default()
    };
    cfg.options.folders = vec!["学习/Rust".into()];
    cfg.options.template = "Templates/草稿.md".into();
    for enabled in [false, true] {
        cfg.options.link_history = enabled;
        store.set_vault_config(cfg.clone());
        let task = store
            .enqueue_text(
                &format!("{{{{title}}}} {enabled}"),
                Some(&format!("demo{enabled}.txt")),
                &["Rust".into()],
                "",
            )
            .unwrap();
        store.sync_step_local(None, Some(&dir), true).await.unwrap();
        let t = store.get(&task.id).unwrap().unwrap();
        let body = fs::read_to_string(dir.join(&t.note_path)).unwrap();
        assert!(
            body.contains("capture_id:")
                && body.contains("{{title}}")
                && body.contains("tags: [\"Rust\"]"),
            "{body}"
        );
        assert_eq!(body.contains("[[学习/Rust/Rust 手册]]"), enabled, "{body}");
        assert!(!body.contains("日记") && !body.contains("私人正文"));
        assert!(!t.result.contains("Rust 手册"));
    }
    assert_eq!(
        fs::read_to_string(dir.join("学习/Rust/Rust 手册.md")).unwrap(),
        "私人正文"
    );
}
