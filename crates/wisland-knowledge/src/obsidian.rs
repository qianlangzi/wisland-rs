use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

use chrono::{Local, SecondsFormat, TimeZone};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[path = "navigation.rs"]
pub(crate) mod navigation;

use crate::{
    INTERVIEW_FOLDER, KnowledgeError, KnowledgeTask,
    files::{StagedFile, fold, hash_reader, safe_name},
    wire_json,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteWriteResult {
    Written {
        note_path: String,
        note_hash: String,
    },
    Conflict,
}

pub fn write_note(
    vault_dir: &Path,
    task: &KnowledgeTask,
    title: &str,
    summary: &str,
    points: &[String],
    folder: &str,
) -> Result<NoteWriteResult, KnowledgeError> {
    let root = fs::canonicalize(vault_dir)?;
    if !root.join(".obsidian").is_dir() {
        return Err(KnowledgeError::InvalidInput(
            "select an Obsidian vault containing .obsidian",
        ));
    }
    if task.disposition != "active" {
        return Err(KnowledgeError::InvalidInput(
            "only active tasks can write notes",
        ));
    }
    let result: Value = if task.result.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&task.result)?
    };
    let title = if title.is_empty() { &task.name } else { title };
    let note_path = if task.note_path.is_empty() {
        let filename = if task.interview_mode {
            safe_name(&title.replace('?', "？"), 100)
        } else {
            safe_name(title, 32)
        };
        capture_path(&root, folder, &filename, &task.id, &HashSet::new())?
    } else {
        task.note_path.replace('\\', "/")
    };
    let note = vault_path(&root, &note_path)?;
    let existing_hash = optional_file(&note)?.map(hash_reader).transpose()?;
    if let Some(existing) = &existing_hash
        && !task.note_hash.is_empty()
        && existing != &task.note_hash
    {
        return Ok(NoteWriteResult::Conflict);
    }

    let extension = Path::new(&task.name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    let suffix = if !extension.is_empty()
        && extension
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        format!(".{}", extension.to_ascii_lowercase())
    } else {
        String::new()
    };
    let attachment = match result["existing_attachment"].as_str() {
        Some(relative)
            if !relative.is_empty() && optional_file(&vault_path(&root, relative)?)?.is_some() =>
        {
            relative.replace('\\', "/")
        }
        _ => {
            let source_hash = hash_reader(File::open(&task.path)?)?;
            choose_path(
                &root,
                "05 Resources/Attachments",
                &safe_name(&format!("{title}-原始材料"), 32),
                &suffix,
                &HashSet::new(),
                |candidate| Ok(hash_reader(File::open(candidate)?)? == source_hash),
            )?
        }
    };
    let mut siblings = Vec::new();
    let content = if task.interview_mode && result["status"] == "processed" {
        let mut reserved = HashSet::from([fold(&note_path)]);
        let mut related = Vec::new();
        for question in result["interview_questions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .skip(1)
        {
            // Same deterministic ID as the integrated client's uuid5(NAMESPACE_URL, ...).
            let key = format!("{}:{question}", task.id);
            let id = Uuid::new_v5(&Uuid::NAMESPACE_URL, key.as_bytes()).to_string();
            let name = safe_name(&question.replace('?', "？"), 100);
            let path = capture_path(&root, INTERVIEW_FOLDER, &name, &id, &reserved)?;
            reserved.insert(fold(&path));
            if optional_file(&vault_path(&root, &path)?)?.is_none() {
                let body =
                    render_question(task, &result, &id, question, &attachment, [&note_path[..]])?;
                siblings.push((path.clone(), body));
            }
            related.push(path);
        }
        let links = related.iter().map(String::as_str).chain(
            result["related_notes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item["path"].as_str()),
        );
        render_question(task, &result, &task.id, title, &attachment, links)?
    } else {
        render_note(task, title, summary, points, &attachment, &result)?
    };
    let checksum = format!("{:x}", Sha256::digest(content.as_bytes()));
    if let Some(existing) = &existing_hash
        && existing != &checksum
        && (task.manual_note || task.note_hash.is_empty())
    {
        return Ok(NoteWriteResult::Conflict);
    }

    let target = vault_path(&root, &attachment)?;
    if optional_file(&target)?.is_none() {
        let directory = make_parent(&root, &attachment)?;
        let (staged, mut file) = StagedFile::new(&directory)?;
        io::copy(&mut File::open(&task.path)?, &mut file)?;
        file.sync_all()?;
        drop(file);
        staged.publish_new(&target)?;
    }

    // Publish the main note last. Retrying a partial write reuses siblings by capture ID.
    for (relative, body) in siblings {
        let directory = make_parent(&root, &relative)?;
        let (staged, mut file) = StagedFile::new(&directory)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        drop(file);
        staged.publish_new(&vault_path(&root, &relative)?)?;
    }
    if existing_hash.as_ref() != Some(&checksum) {
        let directory = make_parent(&root, &note_path)?;
        let (staged, mut file) = StagedFile::new(&directory)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        let current = optional_file(&vault_path(&root, &note_path)?)?
            .map(hash_reader)
            .transpose()?;
        if current != existing_hash {
            return Ok(NoteWriteResult::Conflict);
        }
        if existing_hash.is_some() {
            staged.replace(&note)?;
        } else if let Err(error) = staged.publish_new(&note) {
            if error.kind() == io::ErrorKind::AlreadyExists {
                return Ok(NoteWriteResult::Conflict);
            }
            return Err(error.into());
        }
    }
    Ok(NoteWriteResult::Written {
        note_path,
        note_hash: checksum,
    })
}

fn make_parent(root: &Path, relative: &str) -> Result<PathBuf, KnowledgeError> {
    let target = vault_path(root, relative)?;
    let directory = target
        .parent()
        .ok_or_else(|| KnowledgeError::UnsafePath(target.clone()))?;
    fs::create_dir_all(directory)?;
    vault_path(root, relative)?;
    Ok(directory.to_owned())
}

fn vault_path(root: &Path, relative: &str) -> Result<PathBuf, KnowledgeError> {
    let relative = Path::new(relative);
    let unsafe_path = || KnowledgeError::UnsafePath(relative.to_owned());
    let mut target = root.to_owned();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(unsafe_path());
        };
        let part = part.to_str().ok_or_else(unsafe_path)?;
        if part.ends_with([' ', '.'])
            || part
                .chars()
                .any(|character| character <= '\x1f' || "<>:\"|?*[]#^\\".contains(character))
            || (safe_name(part, part.chars().count()) != part && !part.starts_with(' '))
        {
            return Err(unsafe_path());
        }
        target.push(part);
        match fs::symlink_metadata(&target) {
            Ok(info) if info.is_symlink() || !fs::canonicalize(&target)?.starts_with(root) => {
                return Err(unsafe_path());
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    if target == root {
        return Err(unsafe_path());
    }
    Ok(target)
}

pub fn existing_note(vault: &Path, relative: &str) -> Result<PathBuf, KnowledgeError> {
    let root = fs::canonicalize(vault)?;
    let path = vault_path(&root, relative)?;
    if optional_file(&path)?.is_none() {
        return Err(KnowledgeError::InvalidInput("找不到已入库的笔记"));
    }
    Ok(path)
}

fn optional_file(path: &Path) -> Result<Option<File>, KnowledgeError> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() => Ok(Some(File::open(path)?)),
        Ok(_) => Err(KnowledgeError::UnsafePath(path.to_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn capture_path(
    root: &Path,
    folder: &str,
    name: &str,
    id: &str,
    reserved: &HashSet<String>,
) -> Result<String, KnowledgeError> {
    let id_line = format!("capture_id: {}", json!(id));
    choose_path(root, folder, name, ".md", reserved, |path| {
        let mut bytes = Vec::new();
        File::open(path)?.take(8192).read_to_end(&mut bytes)?;
        let prefix = String::from_utf8_lossy(&bytes);
        let mut lines = prefix.trim_start_matches('\u{feff}').lines();
        Ok(lines.next() == Some("---")
            && lines
                .take_while(|line| *line != "---")
                .any(|line| line == id_line))
    })
}

fn choose_path(
    root: &Path,
    folder: &str,
    base: &str,
    suffix: &str,
    reserved: &HashSet<String>,
    same: impl Fn(&Path) -> Result<bool, KnowledgeError>,
) -> Result<String, KnowledgeError> {
    for number in 1..=10_000 {
        let counter = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let name = format!("{base}{counter}{suffix}");
        let relative = if folder.is_empty() {
            name
        } else {
            format!("{}/{name}", folder.replace('\\', "/"))
        };
        if reserved.contains(&fold(&relative)) {
            continue;
        }
        let path = vault_path(root, &relative)?;
        match fs::symlink_metadata(&path) {
            Ok(info) if info.is_file() && same(&path)? => return Ok(relative),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(relative),
            Err(error) => return Err(error.into()),
        }
    }
    Err(KnowledgeError::InvalidInput(
        "too many files with the same title",
    ))
}

fn field<'a>(result: &'a Value, key: &str) -> &'a str {
    result[key].as_str().unwrap_or_default()
}

fn render_question<'a>(
    task: &KnowledgeTask,
    result: &Value,
    id: &str,
    title: &str,
    attachment: &str,
    links: impl IntoIterator<Item = &'a str>,
) -> Result<String, KnowledgeError> {
    let mut tags = vec!["面试"];
    for tag in &task.user_tags {
        if !tags.contains(&tag.as_str()) {
            tags.push(tag);
        }
    }
    let mut content = format!(
        "---\nsource: \"wisland\"\ncapture_id: {}\ntags: {}\n---\n\n# {title}\n\n",
        json!(id),
        wire_json::to_string(&tags)?
    );
    if id == task.id {
        for text in [
            task.instructions.as_str(),
            task.edited_body.as_deref().unwrap_or_default(),
        ] {
            if !text.is_empty() {
                content.push_str(text);
                content.push_str("\n\n");
            }
        }
    }
    let mut seen = HashSet::new();
    let related = links
        .into_iter()
        .filter_map(wiki_path)
        .filter(|link| seen.insert(*link))
        .map(|link| format!("- [[{link}]]"))
        .collect::<Vec<_>>()
        .join("\n");
    section(&mut content, "相关题目与资料", &related);
    if result["wisland_index"] == true {
        navigation::append_link(&mut content);
    }
    let prefix = if task.kind == "image" { "!" } else { "" };
    content.push_str(&format!("## 原始材料\n\n{prefix}[[{attachment}]]\n"));
    let source = field(result, "source_url");
    if !source.is_empty() {
        content.push_str(&format!("\n来源：<{source}>\n"));
    }
    Ok(content)
}

fn render_note(
    task: &KnowledgeTask,
    title: &str,
    summary: &str,
    points: &[String],
    attachment: &str,
    result: &Value,
) -> Result<String, KnowledgeError> {
    let created = Local
        .timestamp_opt(task.created.floor() as i64, 0)
        .single()
        .ok_or(KnowledgeError::InvalidInput("invalid capture date"))?
        .to_rfc3339_opts(SecondsFormat::Secs, false);
    let status = result["status"].as_str().unwrap_or("processed");
    let ai_tags: Vec<_> = result["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .take(5)
        .filter_map(Value::as_str)
        .collect();
    let mut seen = HashSet::new();
    let tags: Vec<String> = task
        .user_tags
        .iter()
        .map(String::as_str)
        .chain(ai_tags.iter().copied())
        .map(|tag| {
            tag.chars()
                .filter(|character| character.is_alphanumeric() || "_/-".contains(*character))
                .collect::<String>()
        })
        .filter(|tag| seen.insert(tag.clone()))
        .collect();
    let link = format!(
        "{}[[{attachment}]]",
        if task.kind == "image" { "!" } else { "" }
    );
    let source = field(result, "source_url");
    let index_only = result["index_only"].as_bool().unwrap_or(false);
    let mut content = String::from("---\n");
    for (key, value) in [
        ("type", json!("resource")),
        ("source", json!("wisland")),
        ("capture_id", json!(task.id)),
        ("task_id", json!(task.id)),
        ("created", json!(created)),
        ("status", json!(status)),
        ("tags", json!(tags)),
        ("user_tags", json!(task.user_tags)),
        ("ai_tags", json!(ai_tags)),
        ("category", json!(field(result, "category"))),
        ("topic", json!(field(result, "topic"))),
        (
            "agent_managed",
            json!(result["organized"].as_bool().unwrap_or(false)),
        ),
    ] {
        content.push_str(&format!("{key}: {}\n", wire_json::to_string(&value)?));
    }
    let heading = if index_only {
        "AI 资料索引，原件保留；阅读范围见下。"
    } else {
        "AI 整理草稿，请结合原始材料核对。"
    };
    content.push_str(&format!("---\n\n# {title}\n\n> {heading}\n\n"));
    section(&mut content, "我的补充说明", &task.instructions);
    if index_only {
        section(
            &mut content,
            "阅读范围",
            result["coverage"]["label"]
                .as_str()
                .unwrap_or("基于有限预览生成索引，未阅读全文"),
        );
        section(&mut content, "资料用途", field(result, "purpose"));
    }
    if task.metadata_version
        > result["metadata_version"]
            .as_i64()
            .unwrap_or(task.sent_version.max(0))
    {
        content.push_str(
            "> 标签或说明在上传后更新，本次 AI 结果未使用这些新修改；可在知识页重新整理。\n\n",
        );
    }
    append_references(&mut content, result);
    if result["wisland_index"] == true {
        navigation::append_link(&mut content);
    }
    section(
        &mut content,
        "摘要",
        if summary.is_empty() {
            "尚未提取正文，已保留原始材料。"
        } else {
            summary
        },
    );
    let bullets = if points.is_empty() {
        "- 未提取到可确认的要点。".to_owned()
    } else {
        points
            .iter()
            .map(|point| format!("- {point}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    section(&mut content, "关键点", &bullets);
    if !index_only {
        let mut original = field(result, "original").to_owned();
        if task.kind == "text" || (task.kind == "url" && original.is_empty()) {
            original =
                if let Some(edited) = task.edited_body.as_ref().filter(|_| task.kind == "text") {
                    edited.clone()
                } else {
                    String::from_utf8_lossy(&fs::read(&task.path)?)
                        .trim_start_matches('\u{feff}')
                        .to_owned()
                };
        }
        if let Some(aliases) = result["attachment_aliases"].as_object() {
            let pattern =
                regex::Regex::new(r"\[\[([^\]|]+)([^\]]*)\]\]").expect("fixed wiki-link pattern");
            original = pattern
                .replace_all(&original, |captures: &regex::Captures<'_>| {
                    format!(
                        "[[{}{}]]",
                        aliases
                            .get(&captures[1])
                            .and_then(Value::as_str)
                            .unwrap_or(&captures[1]),
                        &captures[2]
                    )
                })
                .into_owned();
        }
        section(
            &mut content,
            "提取正文 / 原始文字",
            if original.is_empty() {
                "该材料尚无可用文字提取结果。"
            } else {
                &original
            },
        );
    }
    if index_only || task.kind != "text" {
        section(
            &mut content,
            "我补充的正文",
            task.edited_body.as_deref().unwrap_or_default(),
        );
    }
    section(&mut content, "原始材料", &link);
    if !source.is_empty() {
        content.push_str(&format!("来源：<{source}>\n\n"));
    }
    if !field(result, "warning").is_empty() {
        content.push_str(&format!("## 处理说明\n\n{}\n", field(result, "warning")));
    }
    Ok(content)
}

fn section(content: &mut String, title: &str, text: &str) {
    if !text.is_empty() {
        content.push_str(&format!("## {title}\n\n{text}\n\n"));
    }
}

fn wiki_path(path: &str) -> Option<&str> {
    (!path.is_empty() && !path.contains(['[', ']', '|', '\n', '\r']))
        .then(|| path.strip_suffix(".md").unwrap_or(path))
}

fn append_references(content: &mut String, result: &Value) {
    let sources = result["source_notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(wiki_path)
        .map(|path| format!("- [[{path}]]"))
        .collect::<Vec<_>>()
        .join("\n");
    section(content, "原始收集记录", &sources);
    if let Some(topic) = wiki_path(field(result, "topic_note")) {
        section(content, "所属专题", &format!("[[{topic}]]"));
    }
    let reviews = result["review_notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|note| format!("- {note}"))
        .collect::<Vec<_>>()
        .join("\n");
    section(content, "校验补充", &reviews);
    let related = result["related_notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let path = wiki_path(field(item, "path"))?;
            let title = field(item, "title")
                .replace('[', "（")
                .replace(']', "）")
                .replace('|', "／")
                .replace(['\n', '\r'], " ");
            let label = if title.is_empty() {
                String::new()
            } else {
                format!("|{title}")
            };
            Some(format!("- [[{path}{label}]]：{}", field(item, "reason")))
        })
        .collect::<Vec<_>>()
        .join("\n");
    section(content, "相关资料", &related);
}
