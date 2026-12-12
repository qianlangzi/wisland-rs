use std::{collections::HashSet, sync::LazyLock};

use regex::Regex;
use serde_json::{Value, json};

use crate::files::fold;

/// Also handles pending results from clients that extracted questions but kept the general title.
pub(crate) fn finalize_interview(result: &mut Value, name: &str) -> bool {
    let mut changed = false;
    if result["read_state"] == "unavailable" && result["interview_questions"] != json!([]) {
        result["interview_questions"] = json!([]);
        changed = true;
    }
    let question = result["interview_questions"][0]
        .as_str()
        .filter(|s| !s.trim().is_empty());
    let sufficient = question.is_some();
    let status = if sufficient {
        "processed"
    } else {
        "source_only"
    };
    let title = match question {
        Some(question) => question.to_owned(),
        None => {
            let title = collapse_whitespace(result["title"].as_str().unwrap_or_default());
            if title.is_empty() {
                std::path::Path::new(name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(name)
                    .to_owned()
            } else {
                title
            }
        }
    };
    if result["title"] != title || result["status"] != status || result["sufficient"] != sufficient
    {
        result["title"] = json!(title);
        result["status"] = json!(status);
        result["sufficient"] = json!(sufficient);
        changed = true;
    }
    changed
}

pub fn clean_question(value: &str) -> String {
    static PREFIX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:\d+[.．、)）]|面试官(?:问)?\s*[:：]\s*)").unwrap());
    static DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d").unwrap());
    let normalized = collapse_whitespace(value);
    let mut value = normalized.trim_matches(['*', ' ']);
    while let Some(prefix) = PREFIX.find(value) {
        let rest = &value[prefix.end()..];
        if prefix.as_str().starts_with('面') {
            value = rest;
        } else if DIGIT.is_match(rest) {
            break;
        } else if DIGIT.is_match(rest.trim_start()) {
            value = rest;
            break;
        } else {
            value = rest.trim_start();
        }
    }
    value.trim().to_owned()
}

fn collapse_whitespace(value: &str) -> String {
    value
        .split(|character: char| {
            character.is_whitespace() || ('\x1c'..='\x1f').contains(&character)
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn extract_interview_questions(
    task_kind: &str,
    source_text: &str,
    points: &[String],
) -> (Vec<String>, Vec<String>) {
    let source = if task_kind == "text" {
        collapse_whitespace(source_text)
    } else {
        String::new()
    };
    let mut seen = HashSet::new();
    let mut questions = Vec::new();
    let mut visible = Vec::new();
    let mut add = |raw: &str| {
        let question = clean_question(raw);
        let wording = question.trim_end_matches(['?', '？']).trim_end();
        if !wording.is_empty()
            && (source.is_empty() || source.contains(wording))
            && seen.insert(fold(wording))
        {
            questions.push(question);
        }
    };
    for point in points {
        let trimmed = point.trim();
        if let Some(batch) = trimmed.strip_prefix("【面试题目】") {
            if let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(batch.trim()) {
                for item in &items {
                    if let Some(raw) = item.as_str() {
                        add(raw);
                    }
                }
            }
        } else if let Some(raw) = trimmed
            .strip_prefix("【面经题目】")
            .or_else(|| trimmed.strip_prefix("【常见题目】"))
        {
            add(raw);
        } else {
            visible.push(point.clone());
        }
    }
    (questions, visible)
}
