//! Declarative templates only. No evaluation, transclusion or network access.
use crate::{KnowledgeError, obsidian::vault_path};
use std::{fs::File, io::Read, path::Path};

pub(crate) fn read(root: &Path, path: &str) -> Result<String, KnowledgeError> {
    if !path.to_ascii_lowercase().ends_with(".md") {
        return Err(KnowledgeError::InvalidInput("请选择仓库中的 Markdown 模板"));
    }
    let file = File::open(vault_path(root, path)?)?;
    let mut text = String::new();
    file.take(128 * 1024 + 1).read_to_string(&mut text)?;
    if text.len() > 128 * 1024 || text.trim().is_empty() {
        return Err(KnowledgeError::InvalidInput("模板为空或超过 128 KiB"));
    }
    Ok(text.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}

pub(crate) fn render(
    template: &str,
    id: &str,
    fields: &[(&str, &str)],
) -> Result<String, KnowledgeError> {
    let (header, body) = if let Some(rest) = template.strip_prefix("---\n") {
        let (head, body) = rest
            .split_once("\n---\n")
            .ok_or(KnowledgeError::InvalidInput("请检查模板开头的 YAML 分隔符"))?;
        (head, body)
    } else {
        ("", template)
    };
    let mut out = format!("---\ncapture_id: {}\n", serde_json::json!(id));
    for line in header.lines() {
        if line.starts_with("capture_id:") {
            continue;
        }
        // In YAML only substitute a complete scalar, quoted as JSON.
        if let Some((key, value)) = line.split_once(':')
            && let Some((name, data)) = fields.iter().find(|(name, _)| value.trim() == *name)
        {
            let value = if *name == "{{tags}}" {
                data.to_string()
            } else {
                serde_json::json!(data).to_string()
            };
            out.push_str(&format!("{key}: {value}\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str("---\n");
    // Single pass: user material containing a placeholder stays literal.
    let mut rest = body;
    while let Some((prefix, token)) = rest.split_once("{{") {
        out.push_str(prefix);
        if let Some((name, value)) = fields
            .iter()
            .find(|(name, _)| token.starts_with(&name[2..]))
        {
            out.push_str(value);
            rest = &token[name.len() - 2..];
        } else {
            out.push_str("{{");
            rest = token;
        }
    }
    out.push_str(rest);
    for key in ["{{attachment}}", "{{links}}", "{{notes}}"] {
        if !body.contains(key)
            && let Some((_, value)) = fields.iter().find(|(k, _)| *k == key)
            && !value.is_empty()
        {
            out.push_str(&format!("\n\n{value}"));
        }
    }
    out.push('\n');
    Ok(out)
}
