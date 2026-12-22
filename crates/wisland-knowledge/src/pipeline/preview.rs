use std::{
    io::{Cursor, Read},
    path::Path,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use quick_xml::{Reader, events::Event};

use super::{PipelineJob, mineru::MinerUConfig};

#[derive(Default)]
pub struct Preview {
    pub text: String,
    pub images: Vec<String>,
    pub label: String,
    pub audio: Option<Vec<u8>>,
    pub url: Option<String>,
}

pub async fn read(job: PipelineJob, mineru: &MinerUConfig) -> (PipelineJob, Preview) {
    if job.kind == "url" {
        let mut p = Preview::default();
        if let Ok(url) = reqwest::Url::parse(String::from_utf8_lossy(&job.source).trim())
            && matches!(url.scheme(), "https" | "http")
            && url.username().is_empty()
            && url.password().is_none()
        {
            p.url = Some(url.to_string());
            if let Some(body) = webpage(url).await {
                p.text = body;
                p.label = "公开网页静态文本预览，未执行脚本或读取登录内容".into();
            }
        }
        return (job, p);
    }
    if matches!(job.kind.as_str(), "video" | "audio") {
        let p = media(&job).await.unwrap_or_default();
        return (job, p);
    }
    if mineru.supports(&job.kind, &job.name)
        && let Some(markdown) = mineru.parse_to_markdown(&job.name, &job.source).await
    {
        let p = Preview {
            text: markdown,
            label: "MinerU 版面解析 Markdown 预览".into(),
            ..Default::default()
        };
        return (job, p);
    }
    tokio::task::spawn_blocking(move || {
        // A malformed document must not terminate the desktop queue worker.
        let p = std::panic::catch_unwind(|| local(&job))
            .ok()
            .flatten()
            .unwrap_or_default();
        (job, p)
    })
    .await
    .expect("preview worker failed")
}

fn local(job: &PipelineJob) -> Option<Preview> {
    let ext = Path::new(&job.name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut p = Preview::default();
    match job.kind.as_str() {
        "text" => {
            p.text =
                String::from_utf8_lossy(&job.source[..job.source.len().min(256_000)]).into_owned();
            p.label = "文字预览".into()
        }
        "image" => {
            let mut reader = image::ImageReader::new(Cursor::new(&job.source))
                .with_guessed_format()
                .ok()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(16384);
            limits.max_image_height = Some(16384);
            limits.max_alloc = Some(128 * 1024 * 1024);
            reader.limits(limits);
            let img = reader.decode().ok()?.thumbnail(1800, 1800);
            let mut out = Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).ok()?;
            p.images.push(format!(
                "data:image/png;base64,{}",
                STANDARD.encode(out.into_inner())
            ));
            p.label = "单张图片缩略预览，未识别的文字请核对原件".into()
        }
        "document" if ext == "pdf" && job.source.len() <= 32 * 1024 * 1024 => {
            p.text = pdf_extract::extract_text_from_mem(&job.source).ok()?;
            p.label = "PDF 文字层预览，未读取扫描图像".into();
        }
        "document" if matches!(ext.as_str(), "docx" | "pptx" | "xlsx") => {
            p.text = office(&job.source, &ext)?;
            p.label = format!("{} 文字预览，不含嵌入图片和图表", ext.to_uppercase())
        }
        _ => return None,
    }
    Some(p)
}

fn office(bytes: &[u8], ext: &str) -> Option<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut files: Vec<_> = archive
        .file_names()
        .filter_map(|name| {
            let n = match (ext, name) {
                ("docx", "word/document.xml") | ("xlsx", "xl/sharedStrings.xml") => 0,
                ("pptx", name) => name
                    .strip_prefix("ppt/slides/slide")?
                    .strip_suffix(".xml")?
                    .parse::<u32>()
                    .ok()?,
                _ => return None,
            };
            Some((n, name.to_owned()))
        })
        .collect();
    files.sort_unstable();
    let mut text = String::new();
    let mut budget = 8 * 1024 * 1024u64;
    for (n, name) in files.into_iter().take(60) {
        let file = archive.by_name(&name).ok()?;
        if file.size() > budget {
            break;
        }
        let mut xml = String::new();
        let size = file.take(budget + 1).read_to_string(&mut xml).ok()?;
        budget = budget.checked_sub(size as u64)?;
        let mut reader = Reader::from_str(&xml);
        let mut visible = false;
        if n > 0 {
            text.push_str(&format!("\n第 {n} 页\n"))
        }
        loop {
            match reader.read_event().ok()? {
                Event::Start(e) => visible = e.local_name().as_ref() == b"t",
                Event::Text(t) if visible => text.push_str(&t.decode().ok()?),
                Event::GeneralRef(r) if visible => {
                    let entity = format!("&{};", r.decode().ok()?);
                    text.push_str(&quick_xml::escape::unescape(&entity).ok()?);
                }
                Event::End(_) if visible => {
                    visible = false;
                    text.push(' ')
                }
                Event::Eof => break,
                _ => {}
            }
            if text.len() > 256_000 {
                return Some(text);
            }
        }
    }
    Some(text)
}

// Accept public IPv4 destinations only. Pin the vetted address and never follow redirects.
async fn webpage(url: reqwest::Url) -> Option<String> {
    if url.port().is_some() {
        return None;
    }
    let host = url.host_str()?;
    let addr = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host, url.port_or_known_default()?)),
    )
    .await
    .ok()?
    .ok()?
    .find(|a| {
        let std::net::IpAddr::V4(v) = a.ip() else {
            return false;
        };
        !v.is_private()
            && !v.is_loopback()
            && !v.is_link_local()
            && !v.is_documentation()
            && !v.is_multicast()
            && !matches!(
                v.octets(),
                [0 | 224..=255, ..] | [100, 64..=127, ..] | [192, 0 | 88, ..] | [198, 18 | 19, ..]
            )
    })?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .resolve(host, addr)
        .build()
        .ok()?;
    let mut resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success()
        || !resp
            .headers()
            .get("content-type")?
            .to_str()
            .ok()?
            .starts_with("text/")
    {
        return None;
    }
    let mut data = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if data.len() + chunk.len() > 2 * 1024 * 1024 {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    let html = String::from_utf8_lossy(&data);
    let mut skip = false;
    let mut out = String::new();
    for (i, part) in html.split('<').enumerate() {
        if i == 0 {
            out.push_str(part);
            continue;
        }
        let Some((tag, value)) = part.split_once('>') else {
            continue;
        };
        match tag
            .split_ascii_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "script" | "style" | "noscript" => skip = true,
            "/script" | "/style" | "/noscript" => skip = false,
            _ => {}
        }
        if !skip {
            out.push(' ');
            out.push_str(value.trim())
        }
    }
    Some(out.split_whitespace().collect::<Vec<_>>().join(" "))
}

async fn media(job: &PipelineJob) -> Option<Preview> {
    use std::process::Stdio;
    let temp = tempfile::tempdir().ok()?;
    let input = temp.path().join("input");
    use tokio::io::AsyncWriteExt;
    let mut input_file = tokio::fs::File::create(&input).await.ok()?;
    input_file.write_all(&job.source).await.ok()?;
    input_file.flush().await.ok()?;
    drop(input_file);
    let mut cmd = tokio::process::Command::new(
        std::env::var_os("KNOWLEDGE_FFMPEG").unwrap_or_else(|| "ffmpeg".into()),
    );
    cmd.current_dir(temp.path())
        .kill_on_drop(true)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,matroska,webm,avi,asf,mp3,ogg,flac,wav,aac",
            "-i",
            "input",
        ]);
    let mut p = Preview::default();
    if job.kind == "video" {
        cmd.args([
            "-t",
            "60",
            "-vf",
            "select='isnan(prev_selected_t)+gte(t-prev_selected_t,12)',scale=960:-2",
            "-fps_mode",
            "vfr",
            "-frames:v",
            "5",
            "frame%d.jpg",
        ]);
    } else {
        cmd.args(["-t", "90", "-vn", "-ac", "1", "-ar", "16000", "clip.wav"]);
    }
    if !tokio::time::timeout(Duration::from_secs(45), cmd.status())
        .await
        .ok()?
        .ok()?
        .success()
    {
        return None;
    }
    if job.kind == "video" {
        for n in 1..=5 {
            if let Ok(frame) = tokio::fs::read(temp.path().join(format!("frame{n}.jpg"))).await {
                p.images
                    .push(format!("data:image/jpeg;base64,{}", STANDARD.encode(frame)))
            }
        }
        p.label = format!("录屏前 60 秒内的 {} 张抽帧，未转写音轨", p.images.len());
    } else {
        p.audio = tokio::fs::read(temp.path().join("clip.wav")).await.ok();
        p.label = "前 90 秒以内的音频转写预览".into();
    }
    Some(p)
}
