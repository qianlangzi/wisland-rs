use std::{fs, path::Path};

use serde_json::{Value, json};

use crate::{INTERVIEW_FOLDER, KnowledgeTask, files::safe_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LayoutPreset {
    #[default]
    Simple,
    Existing,
    Inbox,
    Para,
    Flat,
}

impl LayoutPreset {
    pub fn from_config(raw: &str, vault: Option<&Path>) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "simple" => Self::Simple,
            "inbox" => Self::Inbox,
            "existing" => Self::Existing,
            "para" => Self::Para,
            "flat" => Self::Flat,
            _ => {
                if vault.is_some_and(has_para_markers) {
                    Self::Para
                } else {
                    Self::Simple
                }
            }
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Simple => "simple",
            Self::Existing => "existing",
            Self::Inbox => "inbox",
            Self::Para => "para",
            Self::Flat => "flat",
        }
    }
}

pub fn has_para_markers(dir: &Path) -> bool {
    dir.join("05 Resources").is_dir()
        || dir.join("10 Knowledge Hub").is_dir()
        || dir.join("00 Inbox收件箱").is_dir()
}

pub fn is_obsidian_vault(dir: &Path) -> bool {
    dir.join(".obsidian").is_dir()
}

/// Local-only choices. Only the explicitly selected category names can be
/// included in model metadata. Templates and historical notes stay local.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VaultOptions {
    pub inbox: String,
    pub resources: String,
    pub interview_questions: String,
    pub interview_materials: String,
    pub attachments: String,
    pub index: String,
    pub template: String,
    pub folders: Vec<String>,
    pub link_history: bool,
    pub remember: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultConfig {
    pub preset: LayoutPreset,
    pub profile: String,
    pub categories: Vec<String>,
    pub custom_prompt: String,
    pub options: VaultOptions,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            preset: LayoutPreset::Para,
            profile: "para".into(),
            categories: Vec::new(),
            custom_prompt: String::new(),
            options: Default::default(),
        }
    }
}

pub(crate) const PARA_INDEX: &str = "10 Knowledge Hub/Wisland 索引.md";

impl VaultConfig {
    pub fn resource_folder(&self) -> &str {
        if self.options.resources.is_empty() {
            "05 Resources"
        } else {
            &self.options.resources
        }
    }

    pub fn interview_folder(&self) -> &str {
        if self.options.interview_questions.is_empty() {
            INTERVIEW_FOLDER
        } else {
            &self.options.interview_questions
        }
    }

    /// Older configurations kept interview sources and extracted questions together.
    pub fn interview_material_folder(&self) -> &str {
        if self.options.interview_materials.is_empty() {
            self.interview_folder()
        } else {
            &self.options.interview_materials
        }
    }

    pub fn inbox_folder(&self) -> &str {
        if !self.options.inbox.is_empty() {
            return &self.options.inbox;
        }
        match self.preset {
            LayoutPreset::Para => "00 Inbox收件箱/灵动岛收集",
            LayoutPreset::Flat => "",
            _ => "Wisland/收件箱",
        }
    }

    pub fn attachment_folder(&self) -> &str {
        if !self.options.attachments.is_empty() {
            return &self.options.attachments;
        }
        match self.preset {
            LayoutPreset::Para => "05 Resources/Attachments",
            LayoutPreset::Flat => "Attachments",
            _ => "Wisland/附件",
        }
    }

    pub fn index_path(&self) -> &str {
        if !self.options.index.is_empty() {
            return &self.options.index;
        }
        match self.preset {
            LayoutPreset::Para => PARA_INDEX,
            LayoutPreset::Flat => "Wisland 索引.md",
            _ => "Wisland/总索引.md",
        }
    }

    pub fn selected_folders(&self, root: &Path) -> Vec<String> {
        self.options
            .folders
            .iter()
            .filter(|p| is_folder(root, p))
            .take(MAX_CATEGORIES)
            .cloned()
            .collect()
    }

    pub fn effective_categories(&self, vault: Option<&Path>) -> Vec<String> {
        // Revalidate the snapshot at use time. Adding a new folder to a
        // vault must never silently extend the approved scope.
        if self.preset == LayoutPreset::Existing {
            return vault
                .map(|root| self.selected_folders(root))
                .unwrap_or_default();
        }
        if self.preset == LayoutPreset::Inbox {
            return Vec::new();
        }
        let custom: Vec<String> = self
            .categories
            .iter()
            .filter_map(|c| sanitize_category(c))
            .take(MAX_CATEGORIES)
            .collect();
        if !custom.is_empty() {
            return custom;
        }
        if self.preset == LayoutPreset::Para && self.profile.is_empty() {
            return default_categories_for_profile("para");
        }
        default_categories_for_profile(&self.profile)
    }

    pub fn note_folder(
        &self,
        task: &KnowledgeTask,
        result: &Value,
        vault: Option<&Path>,
    ) -> String {
        if self.preset == LayoutPreset::Inbox {
            return self.inbox_folder().into();
        }
        if task.interview_mode && result["local_archive"] != true {
            return if result["status"] == "processed" {
                self.interview_folder()
            } else {
                self.interview_material_folder()
            }
            .into();
        }
        let processed = result["status"] == "processed";
        if self.preset == LayoutPreset::Existing {
            let allowed = self.effective_categories(vault);
            return allowed_category(&result["category"], &allowed)
                .filter(|_| processed || result["remembered"] == true)
                .unwrap_or_else(|| self.inbox_folder().into());
        }
        if result["local_archive"] == true || (!processed && !self.options.inbox.is_empty()) {
            return self.inbox_folder().into();
        }
        if processed {
            let allowed = self.effective_categories(vault);
            let cat = allowed_category(&result["category"], &allowed);
            match self.preset {
                LayoutPreset::Para => {
                    if let Some(cat) = cat
                        && (result["index_only"] == true || result["organized"] == true)
                    {
                        return format!("{}/{cat}", self.resource_folder());
                    }
                    return format!("{}/灵动岛收集", self.resource_folder());
                }
                LayoutPreset::Simple => {
                    let folder = cat.unwrap_or_else(|| "其他资料".into());
                    return format!("Wisland/{folder}");
                }
                LayoutPreset::Existing | LayoutPreset::Inbox => return self.inbox_folder().into(),
                LayoutPreset::Flat => return String::new(),
            }
        }
        match self.preset {
            LayoutPreset::Para => {
                if result["index_only"] == true || result["organized"] == true {
                    if result["read_state"] == "unavailable" {
                        "00 Inbox收件箱/待解析".into()
                    } else {
                        "00 Inbox收件箱/待补充".into()
                    }
                } else {
                    "00 Inbox收件箱/灵动岛待处理".into()
                }
            }
            LayoutPreset::Simple | LayoutPreset::Existing | LayoutPreset::Inbox => {
                self.inbox_folder().into()
            }
            LayoutPreset::Flat => String::new(),
        }
    }
}

pub(crate) fn allowed_category(value: &Value, allowed: &[String]) -> Option<String> {
    value
        .as_str()
        .and_then(category_path)
        .filter(|name| allowed.contains(name))
}

pub const MAX_CATEGORIES: usize = 24;

pub fn sanitize_category(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.ends_with('.')
        || trimmed.chars().count() > 32
        || trimmed
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*[]#^".contains(c))
    {
        return None;
    }
    let clean = safe_name(trimmed, 32);
    (!clean.is_empty() && clean == trimmed).then_some(clean)
}

/// Relative, portable names only. A nested path is always matched against
/// an explicit local allowlist, never joined directly from model output.
pub fn category_path(raw: &str) -> Option<String> {
    (raw.len() <= 384
        && raw
            .split('/')
            .all(|part| sanitize_category(part).as_deref() == Some(part)))
    .then(|| raw.to_owned())
}

pub fn is_folder(root: &Path, relative: &str) -> bool {
    category_path(relative).is_some()
        && fs::canonicalize(root)
            .ok()
            .and_then(|root| crate::obsidian::vault_path(&root, relative).ok())
            .is_some_and(|path| path.is_dir())
}

/// Explicit discovery only. Never recurse into hidden, reserved or linked
/// directories. Bound work even for a drive root or a large synced vault.
pub fn scan_existing_categories(dir: &Path) -> Vec<String> {
    let mut pending = std::collections::VecDeque::from([(String::new(), 0)]);
    let mut folders = Vec::new();
    let mut budget = 4096;
    while let Some((parent, depth)) = pending.pop_front() {
        let Ok(entries) = fs::read_dir(dir.join(&parent)) else {
            continue;
        };
        for entry in entries.take(budget).flatten() {
            budget -= 1;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || is_reserved_folder(&name)
                || !entry.file_type().is_ok_and(|t| t.is_dir())
            {
                continue;
            }
            let path = if parent.is_empty() {
                name
            } else {
                format!("{parent}/{name}")
            };
            if !is_folder(dir, &path) {
                continue;
            }
            if depth < 5 {
                pending.push_back((path.clone(), depth + 1));
            }
            folders.push(path);
            if folders.len() == 256 || budget == 0 {
                break;
            }
        }
        if folders.len() == 256 || budget == 0 {
            break;
        }
    }
    folders.sort();
    folders
}

pub fn detect_inbox(root: &Path) -> Option<String> {
    [
        "00-收件箱",
        "00 收件箱",
        "00 Inbox收件箱",
        "收件箱",
        "Inbox",
        "00 Inbox",
    ]
    .into_iter()
    .find(|name| is_folder(root, name))
    .map(str::to_owned)
}

pub fn detect_attachments(root: &Path) -> Option<String> {
    let settings = root.join(".obsidian/app.json");
    if let Ok(meta) = fs::symlink_metadata(&settings)
        && meta.is_file()
        && meta.len() <= 128 * 1024
        && !root.join(".obsidian").is_symlink()
        && let Ok(bytes) = fs::read(settings)
        && let Ok(data) = serde_json::from_slice::<Value>(&bytes)
        && let Some(path) = data["attachmentFolderPath"].as_str()
        && is_folder(root, path)
    {
        return Some(path.to_owned());
    }
    [
        "99-附件",
        "附件",
        "Attachments",
        "assets",
        "05 Resources/Attachments",
    ]
    .into_iter()
    .find(|name| is_folder(root, name))
    .map(str::to_owned)
}

fn is_reserved_folder(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "wisland"
            | "attachments"
            | "attachment"
            | "assets"
            | "templates"
            | "template"
            | "node_modules"
            | "target"
            | "附件"
            | "模板"
            | "收件箱"
            | "10 knowledge hub"
    ) || name.starts_with("00 Inbox")
}

pub fn default_categories_for_profile(profile: &str) -> Vec<String> {
    let slice: &[&str] = match profile.trim().to_ascii_lowercase().as_str() {
        "para" => &[
            "技术开发",
            "AI与工具",
            "学习与方法",
            "商业与经济",
            "生活与兴趣",
            "其他资料",
        ],
        "dev" => &[
            "技术开发",
            "AI与工具",
            "系统与架构",
            "学习与方法",
            "其他资料",
        ],
        "academic" => &[
            "论文与文献",
            "实验与数据",
            "课程与笔记",
            "方法与工具",
            "其他资料",
        ],
        "business" => &[
            "行业与市场",
            "商业分析",
            "产品与运营",
            "财务与投资",
            "其他资料",
        ],
        _ => &[
            "工作与项目",
            "学习与笔记",
            "技术与工具",
            "生活与兴趣",
            "参考资料",
            "其他资料",
        ],
    };
    slice.iter().map(|s| (*s).to_owned()).collect()
}

/// Generates a structured result for pure local archiving without calling an LLM.
pub fn local_archive_result(task: &KnowledgeTask) -> Value {
    let stem = Path::new(&task.name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&task.name);
    let source_url = if task.kind == "url" {
        task.body.trim().to_owned()
    } else {
        String::new()
    };
    json!({
        "status": "source_only",
        "local_archive": true,
        "metadata_version": task.metadata_version,
        "sufficient": false,
        "index_only": false,
        "read_state": "available",
        "category": "其他资料",
        "topic": task.user_tags.first().cloned().unwrap_or_else(|| "本地收集".into()),
        "title": stem,
        "summary": "纯本地归档（未启用 AI 整理），原件与补充说明已保存。",
        "points": [],
        "tags": [],
        "source_url": source_url,
    })
}
