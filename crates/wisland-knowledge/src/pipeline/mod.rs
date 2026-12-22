pub mod mineru;
pub mod model;
pub mod preview;
pub mod taxonomy;

use serde_json::Value;

#[derive(Clone, Debug)]
pub struct PipelineJob {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub meta: Value,
    pub source: Vec<u8>,
    pub deep: bool,
}

/// Shared by desktop inference and the HTTP transport. Keep user content
/// and length limits identical regardless of which side runs the model.
pub(crate) fn metadata(
    task: &crate::KnowledgeTask,
    categories: &[String],
    profile: &str,
    custom_prompt: &str,
) -> Result<Value, crate::KnowledgeError> {
    use crate::KnowledgeError;
    use serde_json::json;
    let instructions = if task.interview_mode {
        format!("{}\n{}", crate::INTERVIEW_PROMPT, task.instructions)
            .chars()
            .take(1000)
            .collect()
    } else {
        task.instructions.clone()
    };
    let mut metadata = json!({"tags": task.user_tags, "instructions": instructions, "version": task.metadata_version});
    if !categories.is_empty() {
        metadata["categories"] = json!(categories);
    }
    if !profile.trim().is_empty() {
        metadata["profile"] = json!(profile.trim());
    }
    if !custom_prompt.trim().is_empty() {
        metadata["custom_prompt"] =
            json!(custom_prompt.trim().chars().take(400).collect::<String>());
    }
    if let Some(notes) = task
        .edited_body
        .as_ref()
        .filter(|body| task.kind != "text" && !body.is_empty())
    {
        if notes.chars().count() > 6000 {
            return Err(KnowledgeError::InvalidInput(
                "source notes exceed 6,000 characters",
            ));
        }
        metadata["notes"] = json!(notes);
    }
    Ok(metadata)
}
