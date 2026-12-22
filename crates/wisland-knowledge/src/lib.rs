pub mod catalog;
pub mod client;
pub mod interview;
pub mod obsidian;
pub mod pipeline;
pub mod store;
pub mod tunnel;
pub mod vault;

mod files;
mod template;
mod wire_json;

pub use catalog::{FileKind, INTERVIEW_FOLDER, INTERVIEW_PROMPT, TaskState, classify_filename};
pub use store::{CaptureOptions, KnowledgeStore, KnowledgeTask};
pub use vault::{LayoutPreset, VaultConfig, is_obsidian_vault};

#[derive(Debug, thiserror::Error)]
pub enum KnowledgeError {
    #[error("unsupported file type: {0}")]
    UnsupportedFileType(String),
    #[error("unknown task state: {0}")]
    InvalidState(String),
    #[error("invalid server URL: {0}")]
    InvalidServerUrl(&'static str),
    #[error("{0}")]
    InvalidInput(&'static str),
    #[error("unsafe path: {0}")]
    UnsafePath(std::path::PathBuf),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
}

#[cfg(test)]
mod tests;
