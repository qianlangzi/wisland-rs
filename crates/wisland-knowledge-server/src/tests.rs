use super::*;
use std::{
    fs,
    io::{Cursor, Write},
};
use wisland_knowledge::{
    KnowledgeStore, KnowledgeTask, TaskState,
    client::KnowledgeHttpClient,
    pipeline::{mineru::MinerUConfig, preview, taxonomy},
};

async fn listen(app: Router) -> String {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(tcp, app).await.unwrap() });
    format!("http://{addr}")
}

async fn publish(
    store: &mut KnowledgeStore,
    client: &KnowledgeHttpClient,
    vault: &std::path::Path,
    task: &KnowledgeTask,
) -> KnowledgeTask {
    for _ in 0..400 {
        store.sync_step(Some(client), Some(vault)).await.unwrap();
        let current = store.get(&task.id).unwrap().unwrap();
        assert!(
            !matches!(current.state, TaskState::Retry | TaskState::Failed),
            "{}",
            current.error
        );
        if current.ack {
            return current;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("no acknowledgement")
}

#[tokio::test]
async fn real_client_through_rust_api_to_temporary_vault() {
    let temp = tempfile::tempdir().unwrap();
    let vault = temp.path().join("vault");
    fs::create_dir_all(vault.join(".obsidian")).unwrap();
    let mut store = KnowledgeStore::open_queue(&temp.path().join("queue")).unwrap();
    store.set_organizer_enabled(true);
    let base=listen(Router::new().route("/v1/chat/completions",post(async |Json(payload):Json<Value>|{
        assert_eq!(payload["model"],"fixture");
        let content=payload["messages"][1]["content"].as_str().unwrap();
        assert!(!content.contains("private vault"));
        let points = if content.contains("【面试题目】") {
            json!(["【面试题目】[\"何为幂等？\",\"如何重试？\",\"不存在的题目？\"]"])
        } else { json!(["要点"]) };
        let data=json!({"title":if content.contains("alpha"){"示例甲"}else{"示例乙"},"summary":"测试摘要",
            "topic":"并发设计","category":"技术开发","tags":["Rust"],"points":points,"existing_attachment":"private.md"});
        Json(json!({"choices":[{"message":{"content":data.to_string()}}]}))
    }))).await;
    let state = Arc::new(Service {
        database: temp.path().join("jobs.sqlite"),
        token: "test-local-only-token".into(),
        wake: Notify::new(),
        model: LlmModel {
            base: format!("{base}/v1"),
            key: String::new(),
            name: "fixture".into(),
            speech: None,
            mineru: MinerUConfig::default(),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
        },
    });
    let addr = listen(app(state.clone()).unwrap()).await;
    let client = KnowledgeHttpClient::new(&addr, &state.token).unwrap();
    assert!(
        KnowledgeHttpClient::new(&addr, "bad")
            .unwrap()
            .health()
            .await
            .is_err()
    );
    assert_eq!(client.health().await.unwrap().api_version, 4);
    let a = store.enqueue_text("alpha", None, &[], "").unwrap();
    let a = publish(&mut store, &client, &vault, &a).await;
    assert_eq!(a.state, TaskState::Done);
    assert_eq!(client.poll(&a.id).await.unwrap().state, "acknowledged");
    let first = vault.join(&a.note_path);
    assert!(
        fs::read_to_string(&first)
            .unwrap()
            .contains("[[10 Knowledge Hub/Wisland 索引]]")
    );
    fs::write(&first, "private vault").unwrap();
    let b = store.enqueue_text("beta", None, &[], "").unwrap();
    let b = publish(&mut store, &client, &vault, &b).await;
    assert_eq!(fs::read_to_string(&first).unwrap(), "private vault");
    let second = fs::read_to_string(vault.join(&b.note_path)).unwrap();
    assert!(second.contains("[[05 Resources/技术开发/示例甲]]"));
    assert!(!second.contains("private.md"));
    let index = vault.join("10 Knowledge Hub/Wisland 索引.md");
    let hub = fs::read_to_string(&index).unwrap();
    assert_eq!(hub.matches("## 并发设计").count(), 1);
    assert!(hub.contains("示例甲") && hub.contains("示例乙"));
    assert_eq!(store.list_active(Some("并发设计"), None).unwrap().len(), 2);
    let (questions, _) = store
        .capture_text(
            "何为幂等？\n如何重试？",
            None,
            &[],
            "",
            wisland_knowledge::CaptureOptions {
                interview_mode: true,
                ..Default::default()
            },
        )
        .unwrap();
    let questions = publish(&mut store, &client, &vault, &questions).await;
    assert_eq!(questions.state, TaskState::Done);
    let folder = vault.join(wisland_knowledge::INTERVIEW_FOLDER);
    assert!(
        fs::read_to_string(folder.join("何为幂等？.md"))
            .unwrap()
            .contains("如何重试？]]")
    );
    assert!(
        fs::read_to_string(folder.join("如何重试？.md"))
            .unwrap()
            .contains("何为幂等？]]")
    );
    assert!(!folder.join("不存在的题目？.md").exists());
    assert!(fs::read_to_string(&index).unwrap().contains("何为幂等？]]"));
    fs::write(&index, "手动整理").unwrap();
    let c = store.enqueue_text("gamma", None, &[], "").unwrap();
    let c = publish(&mut store, &client, &vault, &c).await;
    assert_eq!(c.state, TaskState::Done);
    assert!(c.error.contains("索引"));
    assert_eq!(fs::read_to_string(&index).unwrap(), "手动整理");
    let d = store.enqueue_text("delta", None, &[], "").unwrap();
    client.cancel(&d.id).await.unwrap();
    assert!(client.upload(&d).await.is_err());
    assert_eq!(client.poll(&d.id).await.unwrap().state, "cancelled");
    let long = store
        .enqueue_text(&"甲".repeat(18000), None, &[], "")
        .unwrap();
    assert!(store.set_deep_read(&long.id, true).unwrap());
    let long = publish(&mut store, &client, &vault, &long).await;
    let result: Value = serde_json::from_str(&long.result).unwrap();
    assert_eq!(result["index_only"], false);
    assert_eq!(result["original"].as_str().unwrap().chars().count(), 18000);
    assert!(!store.set_deep_read(&long.id, false).unwrap());
    let link = store
        .enqueue_text("http://127.0.0.1/private", None, &[], "")
        .unwrap();
    let link = publish(&mut store, &client, &vault, &link).await;
    assert_eq!(link.state, TaskState::SourceOnly);
    assert!(
        fs::read_to_string(vault.join(link.note_path))
            .unwrap()
            .contains("<http://127.0.0.1/private>")
    );
}

fn job(kind: &str, name: &str, source: Vec<u8>) -> PipelineJob {
    PipelineJob {
        deep: false,
        id: Uuid::new_v4().to_string(),
        kind: kind.into(),
        name: name.into(),
        source,
        meta: json!({}),
    }
}

#[test]
fn upgrades_old_queue_and_bounds_retries_without_reviving_cancellations() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("jobs.db");
    let mut db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE jobs(id TEXT PRIMARY KEY, digest TEXT, kind TEXT, name TEXT, meta TEXT,
        source BLOB, state TEXT NOT NULL, result TEXT, error TEXT NOT NULL DEFAULT '');
        INSERT INTO jobs(id,kind,name,meta,source,state) VALUES('old','text','example','{}',X'41','processing');").unwrap();
    queue::initialize(&mut db).unwrap();
    queue::initialize(&mut db).unwrap();
    for i in 1..=4 {
        let job = queue::claim(Connection::open(&path).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(job.source, b"A");
        assert!(!job.deep);
        queue::finish(&db, &job.id, Err(Failure::Transient("timeout"))).unwrap();
        assert_eq!(
            status(&db, "old").unwrap()["state"],
            if i == 4 { "failed" } else { "queued" }
        );
        assert!(
            queue::claim(Connection::open(&path).unwrap())
                .unwrap()
                .is_none()
        );
        db.execute("UPDATE jobs SET retry_at=0", []).unwrap();
    }
    db.execute("UPDATE jobs SET state='processing',created=1", [])
        .unwrap();
    assert_eq!(queue::cleanup(&db).unwrap(), 0);
    queue::finish(&db, "old", Err(Failure::Permanent("unauthorized"))).unwrap();
    assert_eq!(queue::cleanup(&db).unwrap(), 1);
    assert_eq!(status(&db, "old").unwrap()["state"], "expired");
    db.execute("UPDATE jobs SET state='cancelled'", []).unwrap();
    assert_eq!(queue::finish(&db, "old", Ok("{}".to_owned())).unwrap(), 0);
    assert_eq!(status(&db, "old").unwrap()["state"], "cancelled");
}

#[test]
fn topic_cannot_be_a_path() {
    let allowed = vec!["技术开发".to_owned(), "其他资料".to_owned()];
    assert_eq!(
        taxonomy::classify(
            &json!({"category":"技术开发","topic":"../private"}),
            &allowed
        ),
        ("技术开发".to_owned(), "技术开发".to_owned())
    );
    assert_eq!(
        taxonomy::classify(
            &json!({"category":"invalid","topic":"并发与性能"}),
            &allowed
        ),
        ("其他资料".to_owned(), "并发与性能".to_owned())
    );
}

#[tokio::test]
async fn slides_follow_numeric_order_and_office_text_is_decoded() {
    for (name, entries, expected) in [
        (
            "deck.pptx",
            vec![
                ("ppt/slides/slide10.xml", "最后"),
                ("ppt/slides/slide2.xml", "开头"),
            ],
            "第 2 页\n开头 \n第 10 页\n最后",
        ),
        (
            "note.docx",
            vec![("word/document.xml", "Rust &amp; Obsidian")],
            "Rust & Obsidian",
        ),
    ] {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (file, body) in entries {
            zip.start_file(file, zip::write::SimpleFileOptions::default())
                .unwrap();
            write!(zip, "<a:p><a:t>{body}</a:t></a:p>").unwrap();
        }
        let (_, p) = preview::read(
            job("document", name, zip.finish().unwrap().into_inner()),
            &MinerUConfig::default(),
        )
        .await;
        assert_eq!(p.text.trim(), expected)
    }
}

#[tokio::test]
async fn screenshot_is_converted_to_vision_input() {
    let mut buf = Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(12, 12)
        .write_to(&mut buf, image::ImageFormat::Bmp)
        .unwrap();
    let (_, p) = preview::read(
        job("image", "截图.bmp", buf.into_inner()),
        &MinerUConfig::default(),
    )
    .await;
    assert!(p.images[0].starts_with("data:image/png;base64,iVBOR"));
}

#[tokio::test]
async fn extracts_pdf_text_layer() {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        "<< /Length 42 >>\nstream\nBT /F1 12 Tf 20 250 Td (Rust sample) Tj ET\nendstream",
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut xref = String::from("xref\n0 6\n0000000000 65535 f \n");
    for (n, object) in objects.iter().enumerate() {
        xref.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", n + 1));
    }
    pdf.push_str(&format!(
        "{xref}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
        pdf.len()
    ));
    let (_, p) = preview::read(
        job("document", "notes.pdf", pdf.into_bytes()),
        &MinerUConfig::default(),
    )
    .await;
    assert!(p.text.contains("Rust sample"), "{}", p.text);
}

#[tokio::test]
async fn short_recording_has_a_first_frame_when_ffmpeg_is_configured() {
    let Some(bin) = std::env::var_os("KNOWLEDGE_FFMPEG") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("silent.mp4");
    let output = std::process::Command::new(bin)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=320x180:d=1",
            "-c:v",
            "mpeg4",
        ])
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (_, p) = preview::read(
        job("video", "silent.mp4", fs::read(file).unwrap()),
        &MinerUConfig::default(),
    )
    .await;
    assert_eq!(p.images.len(), 1);
}

#[tokio::test]
async fn direct_model_health_and_local_publication_use_the_selected_model() {
    let base = listen(Router::new().route(
        "/chat/completions",
        post(async |Json(payload): Json<Value>| {
            assert_eq!(payload["model"], "local-test");
            let messages = payload["messages"].as_array().unwrap();
            let content = if messages.len() == 1 {
                assert_eq!(messages[0]["content"], "Reply with OK only.");
                "OK".to_owned()
            } else {
                assert!(
                    messages[0]["content"]
                        .as_str()
                        .unwrap()
                        .contains("保留公式")
                );
                let material: Value =
                    serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
                assert_eq!(material["preview"], "编辑后的材料");
                assert_eq!(material["user"]["categories"], json!(["研究笔记"]));
                json!({"title":"提要","summary":"已解析","category":"研究笔记"}).to_string()
            };
            Json(json!({"choices":[{"message":{"content":content}}]}))
        }),
    ))
    .await;
    let model = LlmModel::new(&base, "", "local-test", None, Default::default()).unwrap();
    model.check_connection().await.unwrap();
    let temp = tempfile::tempdir().unwrap();
    let vault = temp.path().join("vault");
    fs::create_dir_all(&vault).unwrap();
    let mut store = KnowledgeStore::open_queue(&temp.path().join("queue")).unwrap();
    store.set_vault_config(wisland_knowledge::VaultConfig {
        preset: wisland_knowledge::LayoutPreset::Simple,
        profile: "academic".into(),
        categories: vec!["研究笔记".into()],
        custom_prompt: "保留公式".into(),
        options: Default::default(),
    });
    let task = store.enqueue_text("原始内容", None, &[], "").unwrap();
    store
        .update_metadata(&task.id, &[], "", Some("编辑后的材料"))
        .unwrap();
    Connection::open(temp.path().join("queue/queue.sqlite3"))
        .unwrap()
        .execute("UPDATE tasks SET retry_at=0", [])
        .unwrap();
    assert!(
        store
            .sync_step_local(Some(&model), Some(&vault), false)
            .await
            .unwrap()
    );
    let done = store.get(&task.id).unwrap().unwrap();
    assert_eq!(done.state, TaskState::Done, "{}", done.error);
    assert_eq!(done.note_path, "Wisland/研究笔记/提要.md");
    assert!(
        fs::read_to_string(vault.join(done.note_path))
            .unwrap()
            .contains("已解析")
    );
    assert!(!done.sent && done.remote.is_empty());
    store.soft_remove(&task.id).unwrap();
    assert!(!store.get(&task.id).unwrap().unwrap().cancel_pending);
}

#[tokio::test]
async fn model_probe_rejects_http_errors_and_invalid_success_bodies() {
    for status in [
        StatusCode::NOT_FOUND,
        StatusCode::METHOD_NOT_ALLOWED,
        StatusCode::UNAUTHORIZED,
        StatusCode::OK,
    ] {
        let base = listen(
            Router::new()
                .fallback(move || async move { (status, Json(json!({"error":"unexpected"}))) }),
        )
        .await;
        let model = LlmModel::new(&base, "", "probe", None, Default::default()).unwrap();
        assert!(model.check_connection().await.is_err(), "{status}");
    }
}

#[tokio::test]
async fn self_hosted_mineru_supports_json_and_rejects_html() {
    use wisland_knowledge::pipeline::mineru::MinerUMode;
    let base = listen(Router::new().route(
        "/file_parse",
        post(async |headers: HeaderMap| {
            assert_eq!(headers["authorization"], "Bearer fake");
            Json(json!({"results":{"demo":{"md_content":"解析正文"}}}))
        }),
    ))
    .await;
    let mut parser = MinerUConfig {
        mode: MinerUMode::SelfHosted,
        api_url: base,
        token: "fake".into(),
    };
    assert_eq!(
        parser.parse_to_markdown("a.pdf", b"pdf").await.as_deref(),
        Some("解析正文")
    );
    parser.api_url =
        listen(Router::new().fallback(|| async { axum::response::Html("login") })).await;
    assert!(parser.parse_to_markdown("a.pdf", b"pdf").await.is_none());
}

#[tokio::test]
async fn direct_transient_failures_have_a_bounded_retry_budget() {
    let base = listen(Router::new().fallback(|| async { StatusCode::TOO_MANY_REQUESTS })).await;
    let model = LlmModel::new(&base, "", "busy", None, Default::default()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mut store = KnowledgeStore::open_queue(temp.path()).unwrap();
    let db = Connection::open(temp.path().join("queue.sqlite3")).unwrap();
    let task = store.enqueue_text("backoff", None, &[], "").unwrap();
    for attempt in 1..=4 {
        db.execute("UPDATE tasks SET retry_at=0", []).unwrap();
        assert!(
            store
                .sync_step_local(Some(&model), None, false)
                .await
                .unwrap()
        );
        let t = store.get(&task.id).unwrap().unwrap();
        assert_eq!(t.attempts, attempt);
        assert_eq!(
            t.state,
            if attempt == 4 {
                TaskState::Failed
            } else {
                TaskState::Retry
            }
        );
        assert!(
            !store
                .sync_step_local(Some(&model), None, false)
                .await
                .unwrap()
        );
    }
    assert!(store.request_retry(&task.id, false).unwrap());
    assert_eq!(store.get(&task.id).unwrap().unwrap().attempts, 0);
}
