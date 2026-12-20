use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use latch_protocol::AppSettings;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DotState {
    Online,
    Connecting,
    Error,
    Offline,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitFolderInfo {
    pub is_repo: bool,
    pub branch: String,
    pub dirty_count: u32,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveActivity {
    pub active: bool,
    pub tool: String,
    pub detail: String,
    pub ts: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LogEntry {
    #[serde(deserialize_with = "null_as_default")]
    pub seq: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub ts: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub source: String,
    #[serde(deserialize_with = "null_as_default")]
    pub level: String,
    #[serde(deserialize_with = "null_as_default")]
    pub message: String,
    #[serde(alias = "text", deserialize_with = "null_as_default")]
    pub text: String,
}

impl LogEntry {
    #[allow(dead_code)]
    pub fn display_text(&self) -> &str {
        if !self.message.is_empty() {
            &self.message
        } else {
            &self.text
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApprovalItem {
    pub id: Value,
    pub action: String,
    pub detail: String,
    pub reason: String,
    pub command_prefix: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlanItem {
    pub id: u64,
    #[serde(alias = "text")]
    pub task: String,
    #[serde(alias = "done")]
    pub completed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConvStep {
    pub id: String,
    pub index: u64,
    #[serde(alias = "action")]
    pub op: String,
    pub tool: String,
    pub path: String,
    pub folder: String,
    pub added: u64,
    pub removed: u64,
    pub ts: u64,
    pub reverted: bool,
    pub diff: String,
}

impl ConvStep {
    pub fn effective_op(&self) -> &str {
        if self.op.is_empty() {
            "modify"
        } else {
            self.op.as_str()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckpointSummary {
    pub id: String,
    pub short_id: String,
    pub title: String,
    pub folder: String,
    pub conversation_id: String,
    pub summary_preview: String,
    pub content: String,
    pub created_at: u64,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConvContextUsage {
    pub tokens: u64,
    pub calls: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConversationItem {
    pub id: String,
    pub short_id: String,
    pub title: String,
    pub folder: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub steps: Vec<ConvStep>,
    pub plan: Vec<PlanItem>,
    pub checkpoint_count: usize,
    pub latest_checkpoint_id: String,
    pub latest_short_id: String,
    pub legacy_ids: Vec<String>,
    pub summary_preview: String,
    pub checkpoints: Vec<CheckpointSummary>,
    pub context_usage: Option<ConvContextUsage>,
}

impl ConversationItem {
    /// Matches `ui/app.js` logic: prefer `CONV-*`/`CTX-*` IDs, else `latest_short_id`, else `id`.
    pub fn resume_ref(&self) -> String {
        if is_living_conv_id(&self.id) {
            self.id.clone()
        } else if !self.latest_short_id.is_empty() {
            self.latest_short_id.clone()
        } else if !self.short_id.is_empty() {
            self.short_id.clone()
        } else {
            self.id.clone()
        }
    }

    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            &self.id
        } else {
            &self.title
        }
    }

    pub fn active_steps_count(&self) -> usize {
        self.steps.iter().filter(|s| !s.reverted).count()
    }

    pub fn done_plan_count(&self) -> usize {
        self.plan.iter().filter(|p| p.completed).count()
    }

    pub fn total_added_removed(&self) -> (u64, u64) {
        self.steps
            .iter()
            .filter(|s| !s.reverted)
            .fold((0, 0), |(a, r), s| (a + s.added, r + s.removed))
    }

    pub fn matches_query(&self, q_lower: &str) -> bool {
        if q_lower.is_empty() {
            return true;
        }
        if self
            .legacy_ids
            .iter()
            .any(|lid| lid.to_lowercase().contains(q_lower))
        {
            return true;
        }
        [
            self.title.as_str(),
            self.id.as_str(),
            self.short_id.as_str(),
            self.latest_short_id.as_str(),
            self.latest_checkpoint_id.as_str(),
            self.summary_preview.as_str(),
            self.folder.as_str(),
        ]
        .iter()
        .any(|v| v.to_lowercase().contains(q_lower))
    }
}

pub fn is_living_conv_id(id: &str) -> bool {
    let upper = id.to_ascii_uppercase();
    let rest = if let Some(r) = upper.strip_prefix("CONV-") {
        r
    } else if let Some(r) = upper.strip_prefix("CTX-") {
        r
    } else {
        return false;
    };
    rest.len() >= 4 && rest.chars().all(|c| c.is_ascii_alphanumeric())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMeterLevel {
    Normal,
    Warn,
    Urgent,
}

#[derive(Debug, Clone, Copy)]
pub struct ConvContextStats {
    pub tokens: u64,
    pub calls: u64,
    pub budget: u64,
    pub ratio: f32,
    pub level: ContextMeterLevel,
}

impl ConvContextStats {
    pub fn compute(
        inst: &InstanceView,
        conv: Option<&ConversationItem>,
        settings: &AppSettings,
    ) -> Self {
        let inst_usage = &inst.context_usage;
        let budget = inst_usage
            .get("budget")
            .and_then(Value::as_u64)
            .unwrap_or(settings.context_budget_tokens);
        let warn_ratio = inst_usage
            .get("warnRatio")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| (settings.context_warn_pct.max(1) as f64) / 100.0);
        let urgent_ratio = inst_usage
            .get("urgentRatio")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| (settings.context_urgent_pct.max(1) as f64) / 100.0);

        let (tokens, calls) = if let Some(c) = conv {
            if let Some(cu) = &c.context_usage {
                (cu.tokens, cu.calls)
            } else {
                (0, 0)
            }
        } else {
            (
                inst_usage
                    .get("tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                inst_usage
                    .get("calls")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            )
        };

        let ratio = if budget > 0 {
            ((tokens as f64) / (budget as f64)).min(1.0) as f32
        } else {
            0.0
        };
        let level = if budget > 0 && (ratio as f64) >= urgent_ratio {
            ContextMeterLevel::Urgent
        } else if budget > 0 && (ratio as f64) >= warn_ratio {
            ContextMeterLevel::Warn
        } else {
            ContextMeterLevel::Normal
        };

        Self {
            tokens,
            calls,
            budget,
            ratio,
            level,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.budget > 0 || self.tokens > 0
    }

    pub fn fill_pct(&self) -> f32 {
        if self.budget == 0 {
            0.0
        } else if self.tokens > 0 {
            (self.ratio * 100.0).clamp(6.0, 100.0)
        } else {
            0.0
        }
    }

    pub fn label(&self) -> String {
        if self.budget > 0 {
            format!(
                "{} / {}",
                format_tokens_short(self.tokens),
                format_tokens_short(self.budget)
            )
        } else {
            format!("{} / Off", format_tokens_short(self.tokens))
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CommandItem {
    pub id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub command: String,
    #[serde(deserialize_with = "null_as_default")]
    pub cwd: String,
    #[serde(deserialize_with = "null_as_default")]
    pub folder: String,
    #[serde(deserialize_with = "null_as_default")]
    pub status: String,
    #[serde(deserialize_with = "null_as_default")]
    pub background: bool,
    #[serde(alias = "code")]
    pub exit_code: Option<i32>,
    #[serde(alias = "startTime", deserialize_with = "null_as_default")]
    pub started_at: u64,
    #[serde(alias = "endTime", deserialize_with = "null_as_default")]
    pub ended_at: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub output: String,
    #[serde(deserialize_with = "null_as_default")]
    pub output_length: usize,
    #[serde(deserialize_with = "null_as_default")]
    pub output_truncated: bool,
}

impl CommandItem {
    pub fn is_running(&self) -> bool {
        self.status.eq_ignore_ascii_case("running")
    }

    pub fn resolve_owner_folder(&self, inst: &InstanceView) -> String {
        let folders: Vec<&str> = if !inst.folders.is_empty() {
            inst.folders.iter().map(String::as_str).collect()
        } else if !inst.project_dir.is_empty() {
            vec![inst.project_dir.as_str()]
        } else {
            Vec::new()
        };
        let norm_cwd = normalize_path_key(&self.cwd);
        if !norm_cwd.is_empty() {
            let mut best = "";
            let mut best_len = 0usize;
            for f in &folders {
                let nf = normalize_path_key(f);
                if nf.is_empty() {
                    continue;
                }
                if (norm_cwd == nf || norm_cwd.starts_with(&format!("{nf}/")))
                    && nf.len() > best_len
                {
                    best = f;
                    best_len = nf.len();
                }
            }
            if !best.is_empty() {
                return best.to_string();
            }
        }
        if !self.folder.is_empty() {
            return self.folder.clone();
        }
        if !inst.project_dir.is_empty() {
            return inst.project_dir.clone();
        }
        folders.first().copied().unwrap_or("").to_string()
    }

    pub fn matches_folder_filter(&self, inst: &InstanceView, folder_filter: &str) -> bool {
        let trimmed = folder_filter.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
            return true;
        }
        let target = normalize_path_key(trimmed);
        if target.is_empty() {
            return true;
        }
        let owner = self.resolve_owner_folder(inst);
        if normalize_path_key(&owner) == target {
            return true;
        }
        let norm_cwd = normalize_path_key(&self.cwd);
        !norm_cwd.is_empty() && (norm_cwd == target || norm_cwd.starts_with(&format!("{target}/")))
    }

    pub fn format_log_text(&self, full_output: Option<&str>) -> String {
        let exit_str = match self.exit_code {
            Some(c) => format!(" (exit {c})"),
            None => String::new(),
        };
        let ended_str = if self.ended_at > 0 {
            format!(" · Ended: {}", format_time_short(self.ended_at))
        } else {
            String::new()
        };
        let out = full_output.unwrap_or(self.output.as_str());
        let body = if out.trim().is_empty() {
            "(No output captured yet)"
        } else {
            out
        };
        format!(
            "Command: {}\nStatus: {}{exit_str}\nStarted: {}{ended_str}\n\n{body}",
            self.command,
            self.status,
            format_time_short(self.started_at),
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FileHistoryEntry {
    pub id: String,
    pub path: String,
    pub folder: String,
    #[serde(alias = "action")]
    pub op: String,
    pub tool: String,
    pub added: u64,
    pub removed: u64,
    pub ts: u64,
    pub conversation_id: String,
}

impl FileHistoryEntry {
    pub fn effective_op(&self) -> &str {
        if self.op.is_empty() {
            "modify"
        } else {
            self.op.as_str()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomInstructionItem {
    pub id: String,
    pub title: String,
    #[serde(alias = "targetFolder")]
    pub folder: String,
    pub content: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub updated_at: u64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstanceView {
    pub id: String,
    pub name: String,
    pub project_dir: String,
    pub folders: Vec<String>,
    pub disabled_folders: Vec<String>,
    pub folder_git: HashMap<String, GitFolderInfo>,
    pub port: u16,
    pub auth_token: String,
    pub token_rotated_at: u64,
    pub approval_mode: String,
    pub tunnel_provider: String,
    pub tailscale_https_port: u16,
    pub tailscale_path_prefix: String,
    pub tunnel_mode: String,
    pub fixed_public_url: String,
    pub last_public_url: String,
    pub pinned_conversation_ids: Vec<String>,
    pub pinned_conversation_id: String,
    pub allowed_commands: Vec<String>,
    pub custom_instructions: Vec<CustomInstructionItem>,
    pub auto_start: bool,
    pub created_at: u64,
    pub server_status: String,
    pub tunnel_status: String,
    pub public_url: String,
    pub mcp_url: String,
    pub local_mcp_url: String,
    pub error_message: String,
    pub tunnel_action_url: String,
    pub live_activity: Option<LiveActivity>,
    pub logs: Vec<LogEntry>,
    pub history: Vec<FileHistoryEntry>,
    pub conversations: Vec<ConversationItem>,
    pub checkpoints: Vec<CheckpointSummary>,
    pub context_usage: Value,
    pub commands: Vec<CommandItem>,
    pub approvals: Vec<ApprovalItem>,
}

pub struct SortedFolders {
    pub ordered: Vec<String>,
    pub active: Vec<String>,
    pub disabled: Vec<String>,
    pub disabled_set: HashSet<String>,
}

impl InstanceView {
    pub fn from_value(v: Value) -> Option<Self> {
        match serde_json::from_value(v) {
            Ok(parsed) => Some(parsed),
            Err(err) => {
                eprintln!("[latch-desktop] Failed to deserialize InstanceView: {err}");
                None
            }
        }
    }

    pub fn is_running(&self) -> bool {
        self.server_status != "stopped" || self.tunnel_status != "stopped"
    }

    pub fn dot_state(&self) -> DotState {
        if self.server_status == "error" || self.tunnel_status == "error" {
            DotState::Error
        } else if self.server_status == "online" && self.tunnel_status == "online" {
            DotState::Online
        } else if self.server_status == "stopped" && self.tunnel_status == "stopped" {
            DotState::Offline
        } else {
            DotState::Connecting
        }
    }

    pub fn pinned_ids_set(&self) -> HashSet<String> {
        let mut set: HashSet<String> = self
            .pinned_conversation_ids
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect();
        if !self.pinned_conversation_id.is_empty() {
            set.insert(self.pinned_conversation_id.clone());
        }
        set
    }

    pub fn filtered_conversations(
        &self,
        folder_filter: &str,
        search_query: &str,
    ) -> Vec<ConversationItem> {
        let q_lower = search_query.trim().to_lowercase();
        let folder_lower = folder_filter.trim().to_lowercase();
        let all_folders = folder_lower.is_empty() || folder_lower == "all";
        let pinned = self.pinned_ids_set();

        let mut list: Vec<ConversationItem> = self
            .conversations
            .iter()
            .filter(|c| {
                let cf = c.folder.trim().to_lowercase();
                if !all_folders && cf != "all" && cf != folder_lower {
                    return false;
                }
                c.matches_query(&q_lower)
            })
            .cloned()
            .collect();

        list.sort_by(|a, b| {
            let a_pin = pinned.contains(&a.id);
            let b_pin = pinned.contains(&b.id);
            b_pin.cmp(&a_pin).then_with(|| {
                let tb = if b.updated_at > 0 {
                    b.updated_at
                } else {
                    b.created_at
                };
                let ta = if a.updated_at > 0 {
                    a.updated_at
                } else {
                    a.created_at
                };
                tb.cmp(&ta)
            })
        });

        list
    }

    pub fn filtered_instructions(&self, folder_filter: &str) -> Vec<CustomInstructionItem> {
        let f_lower = folder_filter.trim().to_lowercase();
        let all = f_lower.is_empty() || f_lower == "all";
        self.custom_instructions
            .iter()
            .filter(|item| {
                if all {
                    return true;
                }
                let tf = item.folder.trim().to_lowercase();
                tf.is_empty() || tf == "all" || tf == f_lower
            })
            .cloned()
            .collect()
    }

    pub fn filtered_commands(&self, folder_filter: &str) -> Vec<CommandItem> {
        let mut list: Vec<CommandItem> = self
            .commands
            .iter()
            .filter(|c| c.matches_folder_filter(self, folder_filter))
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            b.is_running()
                .cmp(&a.is_running())
                .then_with(|| b.started_at.cmp(&a.started_at))
        });
        list
    }

    pub fn sorted_folders(&self) -> SortedFolders {
        let raw: Vec<String> = if !self.folders.is_empty() {
            self.folders.clone()
        } else if !self.project_dir.is_empty() {
            vec![self.project_dir.clone()]
        } else {
            Vec::new()
        };
        let disabled_set: HashSet<String> = self
            .disabled_folders
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect();
        let mut active = Vec::new();
        let mut disabled = Vec::new();
        for f in raw {
            if disabled_set.contains(&f.to_lowercase()) {
                disabled.push(f);
            } else {
                active.push(f);
            }
        }
        let mut ordered = Vec::with_capacity(active.len() + disabled.len());
        ordered.extend(active.iter().cloned());
        ordered.extend(disabled.iter().cloned());
        SortedFolders {
            ordered,
            active,
            disabled,
            disabled_set,
        }
    }

    pub fn count_conversations_for_folder(&self, folder: &str) -> usize {
        if folder.is_empty() || folder.eq_ignore_ascii_case("all") {
            return self.conversations.len();
        }
        let lower = folder.to_lowercase();
        self.conversations
            .iter()
            .filter(|c| {
                let cf = c.folder.to_lowercase();
                cf == "all" || cf == lower
            })
            .count()
    }

    pub fn git_for_folder(&self, folder: &str) -> Option<&GitFolderInfo> {
        if let Some(info) = self.folder_git.get(folder) {
            return Some(info);
        }
        let lower = folder.to_lowercase();
        self.folder_git
            .iter()
            .find(|(k, _)| k.to_lowercase() == lower)
            .map(|(_, v)| v)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArchivedConversation {
    #[serde(alias = "archiveId")]
    pub id: String,
    #[serde(alias = "conversationId")]
    pub original_id: String,
    pub title: String,
    pub folder: String,
    pub source_instance_name: String,
    pub latest_short_id: String,
    pub latest_checkpoint_id: String,
    pub archived_at: u64,
    pub updated_at: u64,
    pub snapshot_count: usize,
    pub checkpoint_count: usize,
    pub conversation: Option<ConversationItem>,
    pub steps: Vec<ConvStep>,
    pub checkpoints: Vec<CheckpointSummary>,
}

impl ArchivedConversation {
    pub fn from_value(v: Value) -> Option<Self> {
        serde_json::from_value(v).ok()
    }

    pub fn conv_id(&self) -> &str {
        if !self.original_id.is_empty() {
            &self.original_id
        } else if let Some(c) = &self.conversation {
            &c.id
        } else {
            &self.id
        }
    }

    pub fn display_title(&self) -> &str {
        if !self.title.trim().is_empty() {
            &self.title
        } else if let Some(c) = &self.conversation {
            c.display_title()
        } else {
            self.conv_id()
        }
    }

    pub fn resume_ref(&self) -> String {
        if !self.latest_short_id.is_empty() {
            self.latest_short_id.clone()
        } else if !self.latest_checkpoint_id.is_empty() {
            self.latest_checkpoint_id.clone()
        } else if let Some(c) = &self.conversation {
            c.resume_ref()
        } else {
            self.original_id.clone()
        }
    }

    pub fn summary_preview(&self) -> &str {
        if let Some(cp) = self.checkpoints.first() {
            if !cp.summary_preview.trim().is_empty() {
                return &cp.summary_preview;
            }
        }
        if let Some(c) = &self.conversation {
            if !c.summary_preview.trim().is_empty() {
                return &c.summary_preview;
            }
        }
        ""
    }

    pub fn matches_query(&self, q_lower: &str) -> bool {
        if q_lower.is_empty() {
            return true;
        }
        let rid = self.resume_ref();
        [
            self.display_title(),
            self.conv_id(),
            rid.as_str(),
            self.source_instance_name.as_str(),
            self.folder.as_str(),
            self.summary_preview(),
        ]
        .iter()
        .any(|s| s.to_lowercase().contains(q_lower))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectRuleItem {
    #[serde(alias = "name")]
    pub file_name: String,
    #[serde(alias = "filePath")]
    pub path: String,
    #[serde(alias = "projectFolder")]
    pub folder: String,
    pub content: String,
    pub size: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SkillSummaryItem {
    pub id: String,
    pub name: String,
    pub description: String,
    pub scope: String,
    pub source: String,
    #[serde(alias = "filePath")]
    pub path: String,
    pub project_folder: String,
    pub content: String,
}

pub fn normalize_path_key(p: &str) -> String {
    p.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkspaceIntel {
    pub folder: String,
    pub folders: Vec<String>,
    pub git: Option<GitFolderInfo>,
    pub rules: Vec<ProjectRuleItem>,
    pub skills: Vec<SkillSummaryItem>,
}

pub fn folder_label(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return "Workspace".to_string();
    }
    if trimmed.eq_ignore_ascii_case("all") {
        return "All Folders".to_string();
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

pub fn op_letter(op: &str) -> &'static str {
    match op.to_ascii_lowercase().as_str() {
        "create" | "add" | "write" => "A",
        "delete" | "remove" => "D",
        "revert" | "rollback" => "R",
        _ => "M",
    }
}

pub fn build_resume_prompt(brand_title: &str, id_or_short_id: &str, title: &str) -> String {
    let brand = if brand_title.trim().is_empty() {
        "Latch"
    } else {
        brand_title.trim()
    };
    if title.trim().is_empty() {
        format!("@{brand} resume_context conversation_id=\"{id_or_short_id}\"")
    } else {
        format!(
            "@{brand} resume_context conversation_id=\"{id_or_short_id}\" ({})",
            title.trim()
        )
    }
}

pub fn build_editable_context_template(
    brand_title: &str,
    conv: &ConversationItem,
    storage_folder: &str,
) -> String {
    let brand = if brand_title.trim().is_empty() {
        "Latch"
    } else {
        brand_title.trim()
    };
    let cid = if conv.id.is_empty() {
        "CONV-NEW"
    } else {
        conv.id.as_str()
    };
    let title = conv.display_title();
    let created = format_iso_utc(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    );
    format!(
        "# {brand} context checkpoint {cid}\n\n\
         - Resume ID: {cid}\n\
         - Created: {created}\n\
         - Project: {storage_folder}\n\
         - Title: {title}\n\
         - Conversation: {cid}\n\n\
         ## Summary\n\n\n\
         ## Next steps\n\
         - \n\n\
         ## Key files\n\
         - \n"
    )
}

pub fn mask_mcp_url(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    if let Some(idx) = url.to_ascii_lowercase().find("token=") {
        let value_start = idx + 6;
        let rest = &url[value_start..];
        let end_rel = rest.find('&').unwrap_or(rest.len());
        let mut out = String::with_capacity(url.len());
        out.push_str(&url[..value_start]);
        out.push_str("••••••••••••");
        out.push_str(&rest[end_rel..]);
        out
    } else {
        url.to_string()
    }
}

pub fn approval_label(mode: &str) -> &'static str {
    match mode {
        "turbo" => "Turbo · Auto-approve",
        "auto" => "Auto · Smart undo",
        "review" => "Review · Prompt all",
        _ => "Default · Safe",
    }
}

pub fn format_tokens_short(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", (n as f64) / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{}k", (n as f64 / 1_000.0).round() as u64)
    } else {
        n.to_string()
    }
}

pub fn format_number_commas(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        let rem = s.len() - i;
        if i > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Compact human-friendly timestamp (relative for `< 24h`, short date otherwise).
pub fn format_time_short(ts_ms: u64) -> String {
    if ts_ms == 0 {
        return String::new();
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if now_ms >= ts_ms {
        let diff_secs = (now_ms - ts_ms) / 1000;
        if diff_secs < 45 {
            return "just now".to_string();
        }
        if diff_secs < 3600 {
            return format!("{}m ago", diff_secs / 60);
        }
        if diff_secs < 86_400 {
            return format!("{}h ago", diff_secs / 3600);
        }
    }
    let secs = (ts_ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let (_year, month, day) = civil_from_days(days);
    let mon = match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    format!("{mon} {day}, {hour:02}:{min:02}")
}

pub fn format_iso_utc(ts_ms: u64) -> String {
    let secs = (ts_ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let sec = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}
