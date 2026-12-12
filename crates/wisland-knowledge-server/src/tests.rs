use super::*;
use std::{
    fs,
    io::{Cursor, Write},
};
use wisland_knowledge::{KnowledgeStore, KnowledgeTask, TaskState, client::KnowledgeHttpClient};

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
        model: model::Model {
            base: format!("{base}/v1"),
            key: String::new(),
            name: "fixture".into(),
            speech: None,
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

fn job(kind: &str, name: &str, source: Vec<u8>) -> Job {
    Job {
        id: Uuid::new_v4().to_string(),
        kind: kind.into(),
        name: name.into(),
        source,
        meta: json!({}),
    }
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
        let (_, p) = preview::read(job("document", name, zip.finish().unwrap().into_inner())).await;
        assert_eq!(p.text.trim(), expected)
    }
}

#[tokio::test]
async fn screenshot_is_converted_to_vision_input() {
    let mut buf = Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(12, 12)
        .write_to(&mut buf, image::ImageFormat::Bmp)
        .unwrap();
    let (_, p) = preview::read(job("image", "截图.bmp", buf.into_inner())).await;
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
    let (_, p) = preview::read(job("document", "notes.pdf", pdf.into_bytes())).await;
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
    let (_, p) = preview::read(job("video", "silent.mp4", fs::read(file).unwrap())).await;
    assert_eq!(p.images.len(), 1);
}
