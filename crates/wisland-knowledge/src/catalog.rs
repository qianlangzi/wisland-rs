use std::{fmt, path::Path, str::FromStr};

use crate::KnowledgeError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    Image,
    Audio,
    Video,
    Document,
    Text,
}

impl FileKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Document => "document",
            Self::Text => "text",
        }
    }
}

impl fmt::Display for FileKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub fn classify_filename(name: &str) -> Result<FileKind, KnowledgeError> {
    let extension = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    match extension.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" => Ok(FileKind::Image),
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "wma" => Ok(FileKind::Audio),
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "wmv" => Ok(FileKind::Video),
        "pdf" | "doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx" | "epub" | "mobi" => {
            Ok(FileKind::Document)
        }
        "txt" | "md" | "csv" | "json" | "py" | "java" | "js" | "ts" | "html" | "css" | "sql"
        | "log" | "yaml" | "yml" => Ok(FileKind::Text),
        _ => Err(KnowledgeError::UnsupportedFileType(name.to_owned())),
    }
}

macro_rules! task_states {
    ($($variant:ident => $key:literal, $label:literal;)*) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum TaskState { $($variant,)* }
        impl TaskState {
            pub const fn as_str(self) -> &'static str { match self { $(Self::$variant => $key,)* } }
            pub const fn label(self) -> &'static str { match self { $(Self::$variant => $label,)* } }
        }
        impl FromStr for TaskState {
            type Err = KnowledgeError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value { $($key | $label => Ok(Self::$variant),)*
                    _ => Err(KnowledgeError::InvalidState(value.to_owned())) }
            }
        }
    }
}

task_states! {
    Queued => "queued", "待上传";
    Uploading => "uploading", "正在上传";
    LocalProcessing => "local_processing", "本机 AI 整理中";
    Remote => "remote", "云端处理中";
    Received => "received", "待写入";
    Done => "done", "已入库";
    SourceOnly => "source_only", "仅保存来源";
    Retry => "retry", "等待重试";
    Quota => "quota", "等待处理额度";
    Failed => "failed", "处理失败";
    Conflict => "conflict", "写入冲突";
}

impl fmt::Display for TaskState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub const INTERVIEW_PROMPT: &str = concat!(
    "本条用于面试题库。按材料顺序逐字摘录每道清晰、独立的问题，包括标题、问答截图的提问气泡和明确记录的真实追问。",
    "问题无需标明由面试官提出，也可以没有问号。保留措辞和条件，去掉题号和说话人标签。忽略回答正文里的反问与举例。",
    "在 points 的第一项返回一个字符串，内容为【面试题目】后紧跟 JSON 字符串数组，例如【面试题目】[\"原题一？\",\"原题二？\"]。",
    "所有题目放在这个数组中，不分散到其余要点；没有可辨认的题目时写【面试题目】[]。",
);
pub const INTERVIEW_FOLDER: &str = "面试准备/面试题目";
