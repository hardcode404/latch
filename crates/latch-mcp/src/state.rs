use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use crate::browser_tools::BrowserControllerHandle;
use crate::context::{
    folder_meter_key, generate_conversation_id, ContextCompactor, JobSummary, PlanItem,
};
use crate::intel::{load_step_snapshot, save_step_snapshot, StepSnapshotInput};
use crate::mcp_hub::McpHubHandle;
use crate::policy::{
    classify_command, extract_command_prefix, is_command_allowlisted, is_regenerable_delete,
    needs_approval, ApprovalMode, CommandLevel,
};
use crate::sandbox::{
    assert_writable, atomic_write_file, compute_line_diff_counts, find_owning_folder,
    format_iso_utc, get_forbidden_sandbox_reason, is_inside_folders, normalize_lexical,
    path_basename, path_key_lower, realpath_clean, relative_posix, resolve_abs, unix_ms,
    UndoHistory, MAX_DIFF_BYTES, MAX_SNAPSHOT_BYTES,
};
use crate::McpServerConfig;

pub const DEFAULT_PNG_ICON: &[u8] = include_bytes!("../../../images/latch_logo.png");
pub const DEFAULT_SVG_ICON: &[u8] = include_bytes!("../../../images/latch_logo.svg");
pub const APPROVAL_TIMEOUT_MS: u64 = 90_000;
pub const MAX_BODY_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_FINISHED_PROCS: usize = 50;
pub const PROC_RING_LINES: usize = 200;
pub const MAX_RUNNING_JOBS: usize = 8;

#[derive(Debug, Clone)]
pub struct RequestContext {
    pub session_id: String,
    pub public_origin: String,
}

impl Default for RequestContext {
    fn default() -> Self {
        Self {
            session_id: "default".to_string(),
            public_origin: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ToolCallGate {
    pub approved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFileChange {
    pub path: String,
    pub op: String,
    pub added: Option<usize>,
    pub removed: Option<usize>,
    pub first_before: Option<String>,
    pub last_after: Option<String>,
    pub tools: Vec<String>,
    pub times: Vec<u64>,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvStepRecord {
    pub id: String,
    pub index: usize,
    pub ts: u64,
    pub tool: String,
    pub op: String,
    pub abs_path: String,
    pub rel_path: String,
    pub existed_before: bool,
    pub before_content: Option<String>,
    pub after_content: Option<String>,
    pub added: usize,
    pub removed: usize,
    pub reverted: bool,
    pub has_snapshot: bool,
}

#[derive(Debug, Clone)]
pub struct ConversationRecord {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub steps: Vec<ConvStepRecord>,
    pub plan: Vec<PlanItem>,
    pub latest_checkpoint_id: String,
    pub latest_short_id: String,
    pub legacy_ids: Vec<String>,
    pub summary_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceInstruction {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_all_folder")]
    pub target_folder: String,
    #[serde(default)]
    pub content: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_all_folder() -> String {
    "all".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct JobRecord {
    pub id: u64,
    pub command: String,
    pub cwd: String,
    pub start_time_iso: String,
    pub status: String,
    pub end_time: Option<u64>,
    pub logs: Vec<String>,
}

pub enum ProcControlMsg {
    Input(String),
    Eof,
    Kill,
}

pub struct ActiveProcessEntry {
    pub id: String,
    pub command: String,
    pub cwd: String,
    pub background: bool,
    pub pid: Option<u32>,
    pub start_time: u64,
    pub end_time: Option<u64>,
    pub status: String,
    pub code: Option<i32>,
    pub signal: Option<String>,
    pub output_ring: Vec<String>,
    pub partial_line: String,
    pub exit_emitted: bool,
    pub stopped_by_user: bool,
    pub stdin_open: bool,
    pub job_id: Option<u64>,
    pub ctrl_tx: Option<mpsc::UnboundedSender<ProcControlMsg>>,
}

pub struct McpState {
    pub started_at: Instant,
    pub root_dir: PathBuf,
    pub configured_folders: Vec<PathBuf>,
    pub approved_sandbox_folders: HashSet<String>,
    pub is_read_only: bool,
    pub allow_env_files: bool,
    pub http_port: Option<u16>,
    pub control_stdio: bool,
    pub auth_token: Option<String>,
    pub disable_shell: bool,
    pub approval_mode: ApprovalMode,
    pub auto_checkpoint_sec: u64,
    pub list_dir_max_per_folder: usize,
    pub brand_title: String,
    pub brand_icon_data_uri: String,
    pub public_base_path: String,
    pub latch_home_dir: PathBuf,
    pub request_log_path: PathBuf,
    pub log_writes_since_check: u32,

    pub pinned_conversation_ids: Vec<String>,
    pub allowed_command_prefixes: Vec<String>,
    pub extra_skill_dirs: Vec<String>,
    pub app_system_instructions: String,
    pub instance_instructions: Vec<InstanceInstruction>,
    pub relaxed_tool_hints: bool,
    pub disabled_skill_ids: HashSet<String>,
    pub disabled_rule_paths: HashSet<String>,

    pub current_plan: Vec<PlanItem>,
    pub session_to_folder: HashMap<String, PathBuf>,
    pub session_to_conv_id: HashMap<String, String>,
    pub session_to_plan: HashMap<String, Vec<PlanItem>>,
    pub last_active_conv_by_folder: HashMap<String, String>,
    pub conversations: HashMap<String, ConversationRecord>,
    pub next_conv_seq: u64,
    pub next_step_seq: u64,

    pub undo_history: UndoHistory,
    pub session_file_changes: HashMap<String, SessionFileChange>,
    pub session_change_bytes: usize,
    pub context_compactor: ContextCompactor,

    pub active_processes: HashMap<String, ActiveProcessEntry>,
    pub background_jobs: HashMap<u64, JobRecord>,
    pub next_job_id: u64,
    pub next_cmd_id: u64,

    pub control_tx: Option<mpsc::UnboundedSender<Value>>,
    pub shutdown_tx: Option<oneshot::Sender<()>>,
    pub pending_approvals: HashMap<u64, oneshot::Sender<bool>>,
    pub next_approval_id: u64,
    pub sse_sessions: HashMap<String, mpsc::UnboundedSender<String>>,
    pub shutting_down: bool,
    pub mcp_hub: McpHubHandle,
    pub browser: BrowserControllerHandle,
}

pub type SharedState = Arc<Mutex<McpState>>;

pub fn resolve_latch_home_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("LATCH_HOME_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    home.join(".latch")
}

pub fn sanitize_public_base_path(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().trim_matches('/').to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let clipped: String = out.trim_matches('-').chars().take(63).collect();
    let final_s = clipped.trim_end_matches('-');
    if final_s.is_empty() {
        String::new()
    } else {
        format!("/{final_s}")
    }
}

pub fn default_png_data_uri() -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(DEFAULT_PNG_ICON)
    )
}

pub fn parse_icon_data_uri(uri: &str) -> Option<(String, Vec<u8>)> {
    let s = uri.trim();
    if s.len() > 512 * 1024 {
        return None;
    }
    let rest = s.strip_prefix("data:")?;
    let (mime, b64) = rest.split_once(";base64,")?;
    let mime_lower = mime.trim().to_ascii_lowercase();
    if !matches!(
        mime_lower.as_str(),
        "image/png"
            | "image/jpeg"
            | "image/jpg"
            | "image/webp"
            | "image/gif"
            | "image/svg+xml"
    ) {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    Some((mime_lower, bytes))
}

impl McpState {
    pub fn from_config(cfg: &McpServerConfig) -> Self {
        let latch_home_dir = resolve_latch_home_dir();
        let log_dir = latch_home_dir.join("logs");
        let _ = fs::create_dir_all(&log_dir);
        let request_log_path = log_dir.join("server_requests.log");

        let raw_root = cfg
            .root_dir
            .clone()
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| ".".to_string())
            });
        let root_dir = realpath_clean(Path::new(&raw_root))
            .unwrap_or_else(|_| {
                std::env::current_dir()
                    .and_then(|p| realpath_clean(&p))
                    .unwrap_or_else(|_| PathBuf::from(&raw_root))
            });

        let mut approved_sandbox_folders = HashSet::new();
        let mut configured_folders = vec![root_dir.clone()];
        approved_sandbox_folders.insert(path_key_lower(&root_dir));

        if let Ok(extra_json) = std::env::var("LATCH_FOLDERS") {
            if let Ok(arr) = serde_json::from_str::<Vec<String>>(&extra_json) {
                for f in arr {
                    let trimmed = f.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(real) = realpath_clean(Path::new(trimmed)) {
                        if real.is_dir() && get_forbidden_sandbox_reason(&real).is_none() {
                            let key = path_key_lower(&real);
                            approved_sandbox_folders.insert(key.clone());
                            if !configured_folders.iter().any(|x| path_key_lower(x) == key) {
                                configured_folders.push(real);
                            }
                        }
                    }
                }
            }
        }

        let auth_token = if cfg.http_port.is_some() {
            if cfg.no_auth {
                None
            } else {
                cfg.auth_token
                    .clone()
                    .or_else(|| std::env::var("LATCH_TOKEN").ok().filter(|s| !s.is_empty()))
                    .or_else(|| {
                        std::env::var("LATCH_AUTH_TOKEN")
                            .ok()
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| Some(crate::context::random_hex(24)))
            }
        } else {
            None
        };

        let approval_mode = ApprovalMode::parse(&cfg.approval_mode).unwrap_or(ApprovalMode::Default);
        let auto_checkpoint_sec = std::env::var("LATCH_AUTO_CHECKPOINT_SEC")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .map(|v| v.min(300))
            .unwrap_or(60);
        let list_dir_max_per_folder = std::env::var("LATCH_LIST_DIR_MAX_PER_FOLDER")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .map(|v| v.min(500))
            .unwrap_or(25);
        let brand_title = std::env::var("LATCH_BRAND_TITLE")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Latch".to_string());
        let brand_icon_data_uri = std::env::var("LATCH_BRAND_ICON")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(default_png_data_uri);
        let public_base_path = std::env::var("LATCH_PUBLIC_BASE_PATH")
            .ok()
            .map(|s| sanitize_public_base_path(&s))
            .unwrap_or_default();

        let mut pinned_conversation_ids: Vec<String> = std::env::var("LATCH_PINNED_CONVERSATIONS")
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if let Ok(legacy) = std::env::var("LATCH_PINNED_CONVERSATION") {
            let clean = legacy.trim().to_string();
            if !clean.is_empty() && !pinned_conversation_ids.contains(&clean) {
                pinned_conversation_ids.push(clean);
            }
        }

        let allowed_command_prefixes: Vec<String> = std::env::var("LATCH_ALLOWED_COMMANDS")
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();

        let extra_skill_dirs: Vec<String> = std::env::var("LATCH_EXTRA_SKILL_DIRS")
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();

        let app_system_instructions = std::env::var("LATCH_APP_INSTRUCTIONS")
            .ok()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();

        let instance_instructions: Vec<InstanceInstruction> =
            std::env::var("LATCH_INSTANCE_INSTRUCTIONS")
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();

        let relaxed_tool_hints = std::env::var("LATCH_RELAXED_TOOL_HINTS")
            .map(|v| v == "1")
            .unwrap_or(false);

        let disabled_skill_ids: HashSet<String> = std::env::var("LATCH_DISABLED_SKILLS")
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let disabled_rule_paths: HashSet<String> = std::env::var("LATCH_DISABLED_RULES")
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let context_base = std::env::var("LATCH_CONTEXT_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| latch_home_dir.join("context"));
        let context_compactor =
            ContextCompactor::new(context_base, brand_title.clone(), cfg.context_budget);
        let mcp_hub = McpHubHandle::new(latch_home_dir.clone());
        let browser = BrowserControllerHandle::from_env();

        Self {
            started_at: Instant::now(),
            root_dir,
            configured_folders,
            approved_sandbox_folders,
            is_read_only: cfg.read_only,
            allow_env_files: cfg.allow_env,
            http_port: cfg.http_port,
            control_stdio: cfg.control_stdio,
            auth_token,
            disable_shell: cfg.disable_shell,
            approval_mode,
            auto_checkpoint_sec,
            list_dir_max_per_folder,
            brand_title,
            brand_icon_data_uri,
            public_base_path,
            latch_home_dir,
            request_log_path,
            log_writes_since_check: 0,
            pinned_conversation_ids,
            allowed_command_prefixes,
            extra_skill_dirs,
            app_system_instructions,
            instance_instructions,
            relaxed_tool_hints,
            disabled_skill_ids,
            disabled_rule_paths,
            current_plan: Vec::new(),
            session_to_folder: HashMap::new(),
            session_to_conv_id: HashMap::new(),
            session_to_plan: HashMap::new(),
            last_active_conv_by_folder: HashMap::new(),
            conversations: HashMap::new(),
            next_conv_seq: 1,
            next_step_seq: 1,
            undo_history: UndoHistory::default(),
            session_file_changes: HashMap::new(),
            session_change_bytes: 0,
            context_compactor,
            active_processes: HashMap::new(),
            background_jobs: HashMap::new(),
            next_job_id: 1,
            next_cmd_id: 1,
            control_tx: None,
            shutdown_tx: None,
            pending_approvals: HashMap::new(),
            next_approval_id: 1,
            sse_sessions: HashMap::new(),
            shutting_down: false,
            mcp_hub,
            browser,
        }
    }

    pub fn log_info(&self, msg: &str) {
        let _ = writeln!(std::io::stderr(), "[LATCH-MCP] {msg}");
    }

    pub fn append_request_log(&mut self, line: &str) {
        static QUERY_SECRET_RE: OnceLock<Regex> = OnceLock::new();
        static BEARER_SECRET_RE: OnceLock<Regex> = OnceLock::new();
        static HDR_SECRET_RE: OnceLock<Regex> = OnceLock::new();
        let re = QUERY_SECRET_RE
            .get_or_init(|| Regex::new(r"(?i)([?&](?:token|apiKey|auth)=)[^&\s]+").unwrap());
        let bearer_re = BEARER_SECRET_RE
            .get_or_init(|| Regex::new(r"(?i)(bearer\s+)[^\s,;]+").unwrap());
        let hdr_re = HDR_SECRET_RE
            .get_or_init(|| Regex::new(r"(?i)((?:x-latch-token|x-api-key)\s*[:=]\s*)[^\s,;]+").unwrap());
        let safe_q = re.replace_all(line, "${1}[REDACTED]");
        let safe_b = bearer_re.replace_all(&safe_q, "${1}[REDACTED]");
        let mut safe = hdr_re.replace_all(&safe_b, "${1}[REDACTED]").into_owned();
        if let Some(ref tok) = self.auth_token {
            if !tok.is_empty() {
                safe = safe.replace(tok, "[REDACTED]");
            }
        }
        self.log_writes_since_check += 1;
        if self.log_writes_since_check >= 200 {
            self.log_writes_since_check = 0;
            if let Ok(meta) = fs::metadata(&self.request_log_path) {
                if meta.len() > MAX_LOG_BYTES {
                    let rotated = PathBuf::from(format!("{}.1", self.request_log_path.display()));
                    let _ = fs::rename(&self.request_log_path, rotated);
                }
            }
        }
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.request_log_path)
        {
            let _ = f.write_all(safe.as_bytes());
        }
        let _ = std::io::stderr().write_all(safe.as_bytes());
    }

    pub fn send_ipc(&self, payload: Value) -> bool {
        if let Some(ref tx) = self.control_tx {
            tx.send(payload).is_ok()
        } else {
            false
        }
    }

    pub fn emit_activity(&self, mut fields: serde_json::Map<String, Value>) {
        fields.insert("type".to_string(), json!("activity"));
        fields.insert("ts".to_string(), json!(unix_ms()));
        self.send_ipc(Value::Object(fields));
    }

    pub fn emit_context_usage(&self, usage: &crate::context::ContextUsage, conv_id: &str, fallback_folder: &str) {
        let bound_folder = if !conv_id.is_empty() {
            self.conversations
                .get(conv_id)
                .map(|c| c.folder.as_str())
                .filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("all"))
                .unwrap_or("")
        } else {
            ""
        };
        let folder = if !usage.folder.is_empty() && !usage.folder.eq_ignore_ascii_case("all") {
            usage.folder.as_str()
        } else if !bound_folder.is_empty() {
            bound_folder
        } else {
            fallback_folder
        };
        self.send_ipc(json!({
            "type": "context-usage",
            "usage": usage,
            "conversationId": if !conv_id.is_empty() { conv_id } else { usage.conversation_id.as_str() },
            "folder": folder,
        }));
    }

    pub fn get_session_root_dir(&self, session_id: &str) -> PathBuf {
        if !session_id.is_empty() && session_id != "default" {
            if let Some(bound) = self.session_to_folder.get(session_id) {
                if self.approved_sandbox_folders.contains(&path_key_lower(bound)) {
                    return bound.clone();
                }
            }
        }
        self.root_dir.clone()
    }

    pub fn set_session_root_dir(&mut self, session_id: &str, real_folder: PathBuf, update_global: bool) {
        if !session_id.is_empty() && session_id != "default" {
            self.session_to_folder
                .insert(session_id.to_string(), real_folder.clone());
            if update_global {
                self.root_dir = real_folder;
            }
        } else {
            self.root_dir = real_folder;
        }
    }

    pub fn activate_folder_for_session(&mut self, session_id: &str, target_folder: &str) -> PathBuf {
        if target_folder.trim().is_empty() || target_folder.trim().eq_ignore_ascii_case("all") {
            return self.get_session_root_dir(session_id);
        }
        let Ok(real) = realpath_clean(Path::new(target_folder)) else {
            return self.get_session_root_dir(session_id);
        };
        if !self.approved_sandbox_folders.contains(&path_key_lower(&real)) {
            return self.get_session_root_dir(session_id);
        }
        let has_explicit = !session_id.is_empty() && session_id != "default";
        if has_explicit {
            self.set_session_root_dir(session_id, real.clone(), false);
            return real;
        }
        if (self.http_port.is_none() || self.configured_folders.len() <= 1)
            && path_key_lower(&real) != path_key_lower(&self.root_dir)
        {
            self.set_session_root_dir(session_id, real.clone(), true);
            self.notify_project_changed();
        }
        real
    }

    pub fn get_active_folders_list(&self, session_id: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut push_unique = |p: PathBuf| {
            let k = path_key_lower(&p);
            if seen.insert(k) {
                out.push(p);
            }
        };
        push_unique(self.get_session_root_dir(session_id));
        push_unique(self.root_dir.clone());
        for f in &self.configured_folders {
            push_unique(f.clone());
        }
        out
    }

    pub fn get_session_plan(&self, session_id: &str) -> Vec<PlanItem> {
        if !session_id.is_empty() && session_id != "default" {
            if let Some(plan) = self.session_to_plan.get(session_id) {
                return plan.clone();
            }
        }
        self.current_plan.clone()
    }

    pub fn set_session_plan(&mut self, session_id: &str, plan: Vec<PlanItem>) {
        if !session_id.is_empty() && session_id != "default" {
            self.session_to_plan.insert(session_id.to_string(), plan);
        } else {
            self.current_plan = plan;
        }
    }

    pub fn notify_project_changed(&mut self) {
        self.session_file_changes.clear();
        self.session_change_bytes = 0;
        let root_str = self.root_dir.to_string_lossy().into_owned();
        self.send_ipc(json!({ "type": "project-changed", "path": root_str }));
        let mut m = serde_json::Map::new();
        m.insert("kind".to_string(), json!("project-changed"));
        m.insert("root".to_string(), json!(root_str));
        self.emit_activity(m);
    }

    pub fn get_raster_brand_icon(&self) -> (String, Vec<u8>) {
        if let Some((mime, bytes)) = parse_icon_data_uri(&self.brand_icon_data_uri) {
            if mime != "image/svg+xml" {
                return (mime, bytes);
            }
        }
        ("image/png".to_string(), DEFAULT_PNG_ICON.to_vec())
    }

    pub fn get_svg_brand_icon(&self) -> (String, Vec<u8>) {
        if let Some((mime, bytes)) = parse_icon_data_uri(&self.brand_icon_data_uri) {
            if mime == "image/svg+xml" {
                return (mime, bytes);
            }
        }
        ("image/svg+xml".to_string(), DEFAULT_SVG_ICON.to_vec())
    }

    pub fn get_server_icons(&self, public_origin: &str) -> Value {
        if !public_origin.is_empty() {
            let (raster_mime, _) = self.get_raster_brand_icon();
            return json!([
                {
                    "src": format!("{public_origin}/icon.png"),
                    "mimeType": raster_mime,
                    "sizes": ["512x512"]
                },
                {
                    "src": format!("{public_origin}/icon.svg"),
                    "mimeType": "image/svg+xml",
                    "sizes": ["any"]
                }
            ]);
        }
        let uri = if !self.brand_icon_data_uri.is_empty()
            && !self.brand_icon_data_uri.starts_with("data:image/svg+xml")
        {
            self.brand_icon_data_uri.clone()
        } else {
            default_png_data_uri()
        };
        let mime = parse_icon_data_uri(&uri)
            .map(|(m, _)| m)
            .unwrap_or_else(|| "image/png".to_string());
        let sizes = if mime == "image/svg+xml" {
            json!(["any"])
        } else {
            json!(["512x512"])
        };
        json!([{ "src": uri, "mimeType": mime, "sizes": sizes }])
    }

    pub fn get_active_custom_instructions_text(&self, target_dirs: &[PathBuf]) -> String {
        let mut blocks = Vec::new();
        if !self.app_system_instructions.is_empty() {
            let clipped: String = self.app_system_instructions.chars().take(8000).collect();
            blocks.push(format!("### App-Level System Instructions\n{clipped}"));
        }
        let mut norm_dirs = HashSet::new();
        for d in target_dirs {
            norm_dirs.insert(path_key_lower(d));
            if let Ok(real) = realpath_clean(d) {
                norm_dirs.insert(path_key_lower(&real));
            }
        }
        let mut count = 0usize;
        for item in &self.instance_instructions {
            if count >= 12 {
                break;
            }
            if !item.enabled || item.content.trim().is_empty() {
                continue;
            }
            let tf = item.target_folder.trim();
            let matches = tf.is_empty()
                || tf.eq_ignore_ascii_case("all")
                || {
                    let p = normalize_lexical(Path::new(tf));
                    norm_dirs.contains(&path_key_lower(&p))
                        || realpath_clean(&p)
                            .map(|r| norm_dirs.contains(&path_key_lower(&r)))
                            .unwrap_or(false)
                };
            if !matches {
                continue;
            }
            let scope = if tf.is_empty() || tf.eq_ignore_ascii_case("all") {
                "All Folders".to_string()
            } else {
                path_basename(Path::new(tf))
            };
            let title = if item.title.trim().is_empty() {
                "Instance Instruction"
            } else {
                item.title.trim()
            };
            let body: String = item.content.trim().chars().take(6000).collect();
            blocks.push(format!("### {title} [{scope}]\n{body}"));
            count += 1;
        }
        blocks.join("\n\n")
    }

    pub fn resolve_working_dir(&self, session_id: &str, requested: Option<&str>) -> Result<PathBuf, String> {
        let base_default = self.get_session_root_dir(session_id);
        let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(base_default);
        };
        let active = self.get_active_folders_list(session_id);
        if let Some(by_name) = active
            .iter()
            .find(|f| path_basename(f).eq_ignore_ascii_case(raw))
        {
            return Ok(by_name.clone());
        }
        let resolved = crate::sandbox::validate_and_resolve(
            raw,
            &base_default,
            &active,
            crate::sandbox::ResolveOptions {
                allow_non_existent: false,
                strict_multi_folder_write: false,
                allow_env: self.allow_env_files,
            },
        )?;
        if !resolved.is_dir() {
            return Err(format!("Working directory \"{raw}\" is not a directory."));
        }
        Ok(resolved)
    }

    pub fn resolve_folder_hint(&self, session_id: &str, raw: Option<&str>) -> Option<PathBuf> {
        let clean = raw?.trim();
        if clean.is_empty() || clean == "." || clean == "./" || clean == ".\\" {
            return None;
        }
        let active = self.get_active_folders_list(session_id);
        let clean_lower = clean.to_ascii_lowercase();
        if let Some(exact) = active.iter().find(|f| {
            path_key_lower(f) == clean_lower.trim_end_matches(['\\', '/'])
                || path_basename(f).eq_ignore_ascii_case(clean)
        }) {
            return Some(exact.clone());
        }
        if Path::new(clean).is_absolute() {
            let p = normalize_lexical(Path::new(clean));
            return find_owning_folder(&p, &active);
        }
        let stripped = clean
            .strip_prefix("./")
            .or_else(|| clean.strip_prefix(".\\"))
            .unwrap_or(clean);
        let first_seg = stripped.split(['/', '\\']).next().unwrap_or("");
        if !first_seg.is_empty() && first_seg != "." && first_seg != ".." {
            if let Some(by_prefix) = active
                .iter()
                .find(|f| path_basename(f).eq_ignore_ascii_case(first_seg))
            {
                return Some(by_prefix.clone());
            }
        }
        let session_root = self.get_session_root_dir(session_id);
        let def_cand = resolve_abs(&session_root, stripped);
        if is_inside_folders(&def_cand, &active) && def_cand.exists() {
            return find_owning_folder(&def_cand, &active);
        }
        let session_key = path_key_lower(&session_root);
        let other_hits: Vec<PathBuf> = active
            .iter()
            .filter(|f| path_key_lower(f) != session_key)
            .filter(|f| {
                let cand = resolve_abs(f, stripped);
                is_inside_folders(&cand, &active) && cand.exists()
            })
            .cloned()
            .collect();
        if other_hits.len() == 1 {
            return Some(other_hits[0].clone());
        }
        None
    }

    pub fn infer_tool_target_folder(&self, session_id: &str, args: &Value) -> Option<PathBuf> {
        let direct = args
            .get("cwd")
            .or_else(|| args.get("folder"))
            .or_else(|| args.get("folder_path"))
            .and_then(|v| v.as_str());
        if let Some(hit) = self.resolve_folder_hint(session_id, direct) {
            return Some(hit);
        }
        let single = args
            .get("file_path")
            .or_else(|| args.get("path"))
            .and_then(|v| v.as_str());
        if let Some(hit) = self.resolve_folder_hint(session_id, single) {
            return Some(hit);
        }
        if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
            for p in arr {
                if let Some(hit) = self.resolve_folder_hint(session_id, p.as_str()) {
                    return Some(hit);
                }
            }
        }
        if let Some(arr) = args.get("files").and_then(|v| v.as_array()) {
            for item in arr {
                let s = item.as_str().or_else(|| {
                    item.get("path")
                        .or_else(|| item.get("file_path"))
                        .and_then(|v| v.as_str())
                });
                if let Some(hit) = self.resolve_folder_hint(session_id, s) {
                    return Some(hit);
                }
            }
        }
        if let Some(arr) = args.get("key_files").and_then(|v| v.as_array()) {
            for kf in arr {
                if let Some(raw) = kf.as_str() {
                    let head = raw.split(" - ").next().unwrap_or(raw).split(" — ").next().unwrap_or(raw).trim();
                    if let Some(hit) = self.resolve_folder_hint(session_id, Some(head)) {
                        return Some(hit);
                    }
                }
            }
        }
        if let Some(jid) = args.get("job_id").and_then(|v| v.as_u64()) {
            if let Some(job) = self.background_jobs.get(&jid) {
                let active = self.get_active_folders_list(session_id);
                if let Some(hit) = find_owning_folder(Path::new(&job.cwd), &active) {
                    return Some(hit);
                }
            }
        }
        None
    }

    pub fn conversation_matches_folder(conv: &ConversationRecord, folder: &str) -> bool {
        if folder.is_empty() {
            return true;
        }
        let cf = conv.folder.trim().to_ascii_lowercase();
        if cf.is_empty() || cf == "all" {
            return true;
        }
        cf.trim_end_matches(['\\', '/']) == folder.trim().to_ascii_lowercase().trim_end_matches(['\\', '/'])
    }

    pub fn remember_active_conversation_for_folder(&mut self, conv_id: &str, folder: &str) {
        let cf = folder.trim();
        if cf.is_empty() || cf.eq_ignore_ascii_case("all") {
            return;
        }
        self.last_active_conv_by_folder.insert(
            cf.to_ascii_lowercase().trim_end_matches(['\\', '/']).to_string(),
            conv_id.to_string(),
        );
    }

    pub fn get_last_active_conv_id_for_folder(&self, folder: &str) -> Option<String> {
        if folder.is_empty() {
            return None;
        }
        let key = folder.trim().to_ascii_lowercase().trim_end_matches(['\\', '/']).to_string();
        let cid = self.last_active_conv_by_folder.get(&key)?;
        let conv = self.conversations.get(cid)?;
        if Self::conversation_matches_folder(conv, folder) {
            Some(cid.clone())
        } else {
            None
        }
    }

    pub fn is_pinned_conversation(&self, conv_id: &str) -> bool {
        self.pinned_conversation_ids.iter().any(|p| p == conv_id)
    }

    pub fn find_pinned_conv_id(&self, preferred_folder: Option<&str>) -> Option<String> {
        if self.pinned_conversation_ids.is_empty() {
            return None;
        }
        let mut pinned: Vec<&ConversationRecord> = self
            .pinned_conversation_ids
            .iter()
            .filter_map(|id| self.conversations.get(id))
            .filter(|c| match preferred_folder {
                Some(pf) if !pf.is_empty() => Self::conversation_matches_folder(c, pf),
                _ => true,
            })
            .collect();
        pinned.sort_by_key(|c| std::cmp::Reverse(c.updated_at.max(c.created_at)));
        pinned.first().map(|c| c.id.clone())
    }

    pub fn find_latest_conv_id(&self, preferred_folder: Option<&str>) -> Option<String> {
        if let Some(pinned) = self.find_pinned_conv_id(preferred_folder) {
            return Some(pinned);
        }
        let mut candidates: Vec<&ConversationRecord> = self
            .conversations
            .values()
            .filter(|c| match preferred_folder {
                Some(pf) if !pf.is_empty() => Self::conversation_matches_folder(c, pf),
                _ => true,
            })
            .collect();
        candidates.sort_by_key(|c| std::cmp::Reverse(c.updated_at.max(c.created_at)));
        candidates.first().map(|c| c.id.clone())
    }

    pub fn find_conv_id_by_alias(&self, query: &str) -> Option<String> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return None;
        }
        let conv_q = format!("conv-{q}");
        let ctx_q = format!("ctx-{q}");
        for conv in self.conversations.values() {
            if conv.id.eq_ignore_ascii_case(&q)
                || conv.latest_short_id.eq_ignore_ascii_case(&q)
                || conv.latest_checkpoint_id.eq_ignore_ascii_case(&q)
                || conv.id.eq_ignore_ascii_case(&conv_q)
                || conv.latest_short_id.eq_ignore_ascii_case(&ctx_q)
                || conv.legacy_ids.iter().any(|l| l.eq_ignore_ascii_case(&q))
            {
                return Some(conv.id.clone());
            }
        }
        None
    }

    pub fn resolve_conversation_scope(
        &self,
        session_id: &str,
        inferred_folder: Option<&Path>,
        explicit_conv_id: &str,
    ) -> (Option<String>, String, String) {
        let session_root = self.get_session_root_dir(session_id).to_string_lossy().into_owned();
        if !explicit_conv_id.is_empty() {
            if let Some(cid) = self.find_conv_id_by_alias(explicit_conv_id) {
                if let Some(conv) = self.conversations.get(&cid) {
                    let folder =
                        if !conv.folder.is_empty() && !conv.folder.eq_ignore_ascii_case("all") {
                            conv.folder.clone()
                        } else {
                            inferred_folder
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or(session_root)
                        };
                    return (Some(cid.clone()), folder, cid);
                }
            }
        }
        let bound_conv = self
            .session_to_conv_id
            .get(session_id)
            .and_then(|id| self.conversations.get(id));

        if let Some(inf) = inferred_folder {
            let inf_str = inf.to_string_lossy().into_owned();
            if let Some(bc) = bound_conv {
                if Self::conversation_matches_folder(bc, &inf_str) {
                    return (Some(bc.id.clone()), inf_str, bc.id.clone());
                }
            }
            if let Some(last_id) = self.get_last_active_conv_id_for_folder(&inf_str) {
                return (Some(last_id.clone()), inf_str, last_id);
            }
            if let Some(latest_id) = self.find_latest_conv_id(Some(&inf_str)) {
                return (Some(latest_id.clone()), inf_str, latest_id);
            }
            return (None, inf_str.clone(), folder_meter_key(&inf_str));
        }

        if let Some(bc) = bound_conv {
            let folder = if !bc.folder.is_empty() && !bc.folder.eq_ignore_ascii_case("all") {
                bc.folder.clone()
            } else {
                session_root
            };
            return (Some(bc.id.clone()), folder, bc.id.clone());
        }
        if let Some(last_id) = self.get_last_active_conv_id_for_folder(&session_root) {
            return (Some(last_id.clone()), session_root, last_id);
        }
        if let Some(latest_id) = self.find_latest_conv_id(Some(&session_root)) {
            return (Some(latest_id.clone()), session_root, latest_id);
        }
        let mk = folder_meter_key(&session_root);
        (None, session_root, mk)
    }

    pub fn is_generic_title(title: &str) -> bool {
        let t = title.trim();
        if t.is_empty() {
            return true;
        }
        let lower = t.to_ascii_lowercase();
        if lower.starts_with("conversation ")
            && lower["conversation ".len()..].chars().all(|c| c.is_ascii_digit())
        {
            return true;
        }
        if lower.ends_with(" session") {
            return true;
        }
        if (lower.starts_with("conv-") || lower.starts_with("ctx-")) && lower.len() >= 9 {
            return true;
        }
        false
    }

    pub fn get_or_create_active_conversation(
        &mut self,
        session_id: &str,
        explicit_conv_id: Option<&str>,
        force_new: bool,
        explicit_title: Option<&str>,
        target_folder: Option<&str>,
    ) -> String {
        let session_root = self.get_session_root_dir(session_id).to_string_lossy().into_owned();
        let effective_folder = target_folder
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .unwrap_or(session_root);

        let should_bind = |state: &mut McpState, cid: &str, explicit: bool| {
            let can_bind = match state
                .session_to_conv_id
                .get(session_id)
                .and_then(|id| state.conversations.get(id))
            {
                None => true,
                Some(bc) => Self::conversation_matches_folder(bc, &effective_folder) || explicit,
            };
            if can_bind {
                state
                    .session_to_conv_id
                    .insert(session_id.to_string(), cid.to_string());
            }
        };

        if !force_new {
            if let Some(exp) = explicit_conv_id.filter(|s| !s.trim().is_empty()) {
                if let Some(matched_id) = self.find_conv_id_by_alias(exp) {
                    if let Some(f) = self
                        .conversations
                        .get(&matched_id)
                        .map(|c| c.folder.clone())
                    {
                        self.session_to_conv_id
                            .insert(session_id.to_string(), matched_id.clone());
                        self.remember_active_conversation_for_folder(&matched_id, &f);
                        return matched_id;
                    }
                }
            }
            if let Some(bound_id) = self.session_to_conv_id.get(session_id).cloned() {
                if let Some(bc) = self.conversations.get(&bound_id) {
                    let tf_ok = target_folder
                        .filter(|s| !s.is_empty())
                        .map(|tf| Self::conversation_matches_folder(bc, tf))
                        .unwrap_or(true);
                    if tf_ok {
                        let f = bc.folder.clone();
                        self.remember_active_conversation_for_folder(&bound_id, &f);
                        return bound_id;
                    }
                }
            }
            if let Some(last_id) = self.get_last_active_conv_id_for_folder(&effective_folder) {
                should_bind(self, &last_id, false);
                return last_id;
            }
            if let Some(pinned_id) = self.find_pinned_conv_id(Some(&effective_folder)) {
                if let Some(f) = self
                    .conversations
                    .get(&pinned_id)
                    .map(|c| c.folder.clone())
                {
                    should_bind(self, &pinned_id, false);
                    self.remember_active_conversation_for_folder(&pinned_id, &f);
                    return pinned_id;
                }
            }
            if let Some(latest_id) = self.find_latest_conv_id(Some(&effective_folder)) {
                if let Some(f) = self
                    .conversations
                    .get(&latest_id)
                    .map(|c| c.folder.clone())
                {
                    should_bind(self, &latest_id, false);
                    self.remember_active_conversation_for_folder(&latest_id, &f);
                    return latest_id;
                }
            }
        }

        let existing_ids: HashSet<String> = self.conversations.keys().cloned().collect();
        let id = generate_conversation_id(&existing_ids);
        let folder_name = path_basename(Path::new(&effective_folder));
        let title = explicit_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| {
                if folder_name.is_empty() {
                    "Workspace Session".to_string()
                } else {
                    format!("{folder_name} Session")
                }
            });
        let now = unix_ms();
        let conv = ConversationRecord {
            id: id.clone(),
            title: title.clone(),
            folder: effective_folder.clone(),
            created_at: now,
            updated_at: now,
            steps: Vec::new(),
            plan: Vec::new(),
            latest_checkpoint_id: String::new(),
            latest_short_id: id.clone(),
            legacy_ids: Vec::new(),
            summary_preview: String::new(),
        };
        self.conversations.insert(id.clone(), conv);
        should_bind(self, &id, true);
        self.remember_active_conversation_for_folder(&id, &effective_folder);
        let mut m = serde_json::Map::new();
        m.insert("kind".to_string(), json!("conversation-start"));
        m.insert(
            "conversation".to_string(),
            json!({
                "id": id,
                "title": title,
                "folder": effective_folder,
                "createdAt": now,
                "updatedAt": now,
            }),
        );
        self.emit_activity(m);
        id
    }

    pub fn build_fallback_living_context(&self, conv: &ConversationRecord) -> String {
        let folder = if conv.folder.is_empty() {
            self.root_dir.to_string_lossy().into_owned()
        } else {
            conv.folder.clone()
        };
        let mut md = format!(
            "# {}\n\n- Conversation ID: {}\n- Project: {}\n- Updated: {}\n\n",
            if conv.title.is_empty() { &conv.id } else { &conv.title },
            conv.id,
            folder,
            format_iso_utc(conv.updated_at.max(conv.created_at))
        );
        if !conv.summary_preview.is_empty() {
            md.push_str(&format!("## Summary\n{}\n\n", conv.summary_preview));
        }
        if !conv.plan.is_empty() {
            md.push_str("## Plan\n");
            for p in &conv.plan {
                md.push_str(&format!(
                    "- [{}] {}. {}\n",
                    if p.completed { "x" } else { " " },
                    p.id,
                    p.task
                ));
            }
            md.push('\n');
        }
        md.push_str("## Recent File Edits\n");
        if conv.steps.is_empty() {
            md.push_str("- (none recorded yet)\n");
        } else {
            let start = conv.steps.len().saturating_sub(25);
            for s in &conv.steps[start..] {
                md.push_str(&format!(
                    "- #{} {} {} (+{}/-{}){}\n",
                    s.index,
                    s.op.to_ascii_uppercase(),
                    s.rel_path,
                    s.added,
                    s.removed,
                    if s.reverted { " (reverted)" } else { "" }
                ));
            }
        }
        md
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_and_emit_file_change(
        &mut self,
        session_id: &str,
        op: &str,
        resolved: &Path,
        tool: &str,
        before: Option<&str>,
        after: Option<&str>,
        is_dir: bool,
        skip_counts: bool,
    ) {
        let active = self.get_active_folders_list(session_id);
        let owning = find_owning_folder(resolved, &active).unwrap_or_else(|| self.root_dir.clone());
        let is_default_root = path_key_lower(&owning) == path_key_lower(&self.root_dir);
        let rel_inside = relative_posix(&owning, resolved);
        let rel_path = if is_default_root {
            rel_inside
        } else {
            format!("{}/{}", path_basename(&owning), rel_inside)
        };
        let (added, removed) = if skip_counts {
            (Some(0), Some(0))
        } else {
            compute_line_diff_counts(before, after)
        };
        let before_safe = before
            .filter(|s| s.len() <= MAX_DIFF_BYTES)
            .map(String::from);
        let after_safe = after
            .filter(|s| s.len() <= MAX_DIFF_BYTES)
            .map(String::from);
        let now = unix_ms();

        if let Some(entry) = self.session_file_changes.get_mut(&rel_path) {
            if let Some(ref old_after) = entry.last_after {
                self.session_change_bytes = self.session_change_bytes.saturating_sub(old_after.len());
            }
            entry.last_after = after_safe.clone();
            if let Some(ref na) = entry.last_after {
                self.session_change_bytes += na.len();
            }
            entry.is_dir = is_dir;
            if !entry.tools.iter().any(|t| t == tool) {
                entry.tools.push(tool.to_string());
            }
            entry.times.push(now);
            if op == "delete" || op == "revert" || entry.op != "create" {
                entry.op = op.to_string();
            }
            if added.is_none() || removed.is_none() {
                entry.added = None;
                entry.removed = None;
            } else if !skip_counts {
                let (ta, tr) = compute_line_diff_counts(
                    entry.first_before.as_deref(),
                    entry.last_after.as_deref(),
                );
                entry.added = ta;
                entry.removed = tr;
            }
        } else {
            let first_before = if op == "create" {
                None
            } else {
                before_safe.clone()
            };
            if let Some(ref fb) = first_before {
                self.session_change_bytes += fb.len();
            }
            if let Some(ref la) = after_safe {
                self.session_change_bytes += la.len();
            }
            self.session_file_changes.insert(
                rel_path.clone(),
                SessionFileChange {
                    path: rel_path.clone(),
                    op: op.to_string(),
                    added,
                    removed,
                    first_before,
                    last_after: after_safe.clone(),
                    tools: vec![tool.to_string()],
                    times: vec![now],
                    is_dir,
                },
            );
        }

        if self.session_change_bytes > MAX_SNAPSHOT_BYTES {
            for (k, item) in self.session_file_changes.iter_mut() {
                if k == &rel_path {
                    continue;
                }
                if let Some(la) = item.last_after.take() {
                    self.session_change_bytes = self.session_change_bytes.saturating_sub(la.len());
                }
                if self.session_change_bytes > MAX_SNAPSHOT_BYTES {
                    if let Some(fb) = item.first_before.take() {
                        self.session_change_bytes =
                            self.session_change_bytes.saturating_sub(fb.len());
                    }
                }
                if self.session_change_bytes <= MAX_SNAPSHOT_BYTES {
                    break;
                }
            }
        }

        let mut act = serde_json::Map::new();
        act.insert("kind".to_string(), json!("file-change"));
        act.insert("op".to_string(), json!(op));
        act.insert("path".to_string(), json!(rel_path));
        act.insert("added".to_string(), json!(added));
        act.insert("removed".to_string(), json!(removed));
        act.insert("tool".to_string(), json!(tool));
        act.insert("before".to_string(), json!(before_safe));
        act.insert("after".to_string(), json!(after_safe));
        act.insert("isDir".to_string(), json!(is_dir));
        self.emit_activity(act);

        if op != "revert" {
            let owning_str = owning.to_string_lossy().into_owned();
            let conv_id = self.get_or_create_active_conversation(
                session_id,
                None,
                false,
                None,
                Some(&owning_str),
            );
            let step_id = format!("step-{now}-{}", self.next_step_seq);
            self.next_step_seq += 1;
            let abs_str = resolved.to_string_lossy().into_owned();
            let (saved, diff) = save_step_snapshot(
                &self.latch_home_dir,
                &conv_id,
                &step_id,
                StepSnapshotInput {
                    abs_path: &abs_str,
                    rel_path: &rel_path,
                    op,
                    existed_before: op != "create",
                    before_content: if op == "create" {
                        None
                    } else {
                        before_safe.as_deref()
                    },
                    after_content: after_safe.as_deref(),
                    ts: now,
                },
            );
            if let Some(conv) = self.conversations.get_mut(&conv_id) {
                let step = ConvStepRecord {
                    id: step_id.clone(),
                    index: conv.steps.len() + 1,
                    ts: now,
                    tool: tool.to_string(),
                    op: op.to_string(),
                    abs_path: abs_str.clone(),
                    rel_path: rel_path.clone(),
                    existed_before: op != "create",
                    before_content: if op == "create" { None } else { before_safe },
                    after_content: after_safe,
                    added: added.unwrap_or(0),
                    removed: removed.unwrap_or(0),
                    reverted: false,
                    has_snapshot: saved,
                };
                let step_json = json!({
                    "id": step.id,
                    "index": step.index,
                    "ts": step.ts,
                    "tool": step.tool,
                    "op": step.op,
                    "path": step.rel_path,
                    "absPath": step.abs_path,
                    "added": step.added,
                    "removed": step.removed,
                    "reverted": step.reverted,
                    "hasSnapshot": saved,
                    "diff": diff,
                });
                let conv_json = json!({
                    "id": conv.id,
                    "title": conv.title,
                    "folder": conv.folder,
                    "createdAt": conv.created_at,
                    "updatedAt": now,
                });
                conv.steps.push(step);
                conv.updated_at = now;
                let mut cs = serde_json::Map::new();
                cs.insert("kind".to_string(), json!("conversation-step"));
                cs.insert("conversation".to_string(), conv_json);
                cs.insert("step".to_string(), step_json);
                self.emit_activity(cs);
            }
        }
    }

    pub fn job_summaries(&self) -> Vec<JobSummary> {
        self.background_jobs
            .values()
            .map(|j| JobSummary {
                id: j.id,
                status: j.status.clone(),
                command: j.command.clone(),
                cwd: j.cwd.clone(),
            })
            .collect()
    }

    pub fn apply_step_rollback(&self, conv_id: &str, s: &ConvStepRecord) -> Result<(), String> {
        let snap = if s.before_content.is_none() || s.abs_path.is_empty() {
            load_step_snapshot(&self.latch_home_dir, conv_id, &s.id)
        } else {
            None
        };
        let abs_path = if !s.abs_path.is_empty() {
            PathBuf::from(&s.abs_path)
        } else if let Some(sn) = snap.as_ref().filter(|x| !x.abs_path.is_empty()) {
            PathBuf::from(&sn.abs_path)
        } else if !s.rel_path.is_empty() {
            resolve_abs(&self.root_dir, &s.rel_path)
        } else {
            return Err(format!("Missing file path for step {}", s.index));
        };
        let folders = self.get_active_folders_list("default");
        let norm_abs = normalize_lexical(&abs_path);
        if !is_inside_folders(&norm_abs, &folders) {
            return Err(format!(
                "Security Violation: Rollback path \"{}\" is outside active workspace folders.",
                norm_abs.display()
            ));
        }
        if let Ok(meta) = fs::symlink_metadata(&norm_abs) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Security Violation: Refusing to rollback through symbolic link \"{}\".",
                    norm_abs.display()
                ));
            }
        }
        let mut probe = norm_abs.clone();
        while !probe.exists() {
            match probe.parent() {
                Some(parent) if parent != probe => probe = parent.to_path_buf(),
                _ => break,
            }
        }
        let real_probe = realpath_clean(&probe).map_err(|e| {
            format!(
                "Security Violation: Could not verify rollback path \"{}\": {e}",
                norm_abs.display()
            )
        })?;
        if !is_inside_folders(&real_probe, &folders) {
            return Err(format!(
                "Security Violation: Rollback path \"{}\" resolves outside active workspace folders.",
                norm_abs.display()
            ));
        }
        assert_writable(&norm_abs, &folders)?;
        assert_writable(&real_probe, &folders)?;

        let existed_before = s.existed_before
            || snap.as_ref().map(|x| x.existed_before).unwrap_or(false);
        let before_content = s
            .before_content
            .as_deref()
            .or_else(|| snap.as_ref().and_then(|x| x.before_content.as_deref()));

        if s.op == "create" && !existed_before {
            if let Ok(sym_meta) = fs::symlink_metadata(&norm_abs) {
                if sym_meta.file_type().is_symlink() {
                    return Err(format!(
                        "Security Violation: Refusing to delete symbolic link during rollback \"{}\".",
                        norm_abs.display()
                    ));
                }
                let real_target = realpath_clean(&norm_abs).map_err(|e| {
                    format!(
                        "Security Violation: Could not verify rollback target \"{}\": {e}",
                        norm_abs.display()
                    )
                })?;
                if !is_inside_folders(&real_target, &folders) {
                    return Err(format!(
                        "Security Violation: Rollback target \"{}\" escapes workspace folders.",
                        norm_abs.display()
                    ));
                }
                assert_writable(&real_target, &folders)?;
                if sym_meta.is_dir() {
                    fs::remove_dir_all(&norm_abs).map_err(|e| e.to_string())?;
                } else {
                    fs::remove_file(&norm_abs).map_err(|e| e.to_string())?;
                }
            }
            return Ok(());
        }
        if let Some(bc) = before_content {
            atomic_write_file(&norm_abs, bc, &folders)?;
            return Ok(());
        }
        Err(format!("Snapshot unavailable for step {} ({}).", s.index, s.rel_path))
    }

    fn serialize_conv_steps(conv: &ConversationRecord) -> Value {
        Value::Array(
            conv.steps
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "index": s.index,
                        "ts": s.ts,
                        "tool": s.tool,
                        "op": s.op,
                        "path": s.rel_path,
                        "absPath": s.abs_path,
                        "added": s.added,
                        "removed": s.removed,
                        "reverted": s.reverted,
                        "hasSnapshot": s.has_snapshot,
                    })
                })
                .collect(),
        )
    }

    pub fn rollback_conversation_steps(&mut self, conv_id: &str, to_step_index: usize) -> Value {
        let Some(conv_clone) = self.conversations.get(conv_id).cloned() else {
            return json!({ "ok": false, "error": format!("Conversation \"{conv_id}\" not found in active session.") });
        };
        let targets: Vec<ConvStepRecord> = conv_clone
            .steps
            .iter()
            .filter(|s| !s.reverted && s.index > to_step_index)
            .cloned()
            .rev()
            .collect();
        let mut reverted_ids = Vec::new();
        for s in targets {
            if let Err(e) = self.apply_step_rollback(conv_id, &s) {
                return json!({ "ok": false, "error": format!("Failed reverting step {} ({}): {e}", s.index, s.rel_path) });
            }
            reverted_ids.push(s.id);
        }
        let reverted_count = reverted_ids.len();
        if let Some(conv) = self.conversations.get_mut(conv_id) {
            for s in &mut conv.steps {
                if reverted_ids.contains(&s.id) {
                    s.reverted = true;
                }
            }
            conv.updated_at = unix_ms();
            let steps = Self::serialize_conv_steps(conv);
            return json!({
                "ok": true,
                "conversationId": conv_id,
                "toStepIndex": to_step_index,
                "revertedCount": reverted_count,
                "steps": steps,
            });
        }
        json!({ "ok": false, "error": "Conversation missing." })
    }

    pub fn rollback_single_step(&mut self, conv_id: &str, step_id: &str) -> Value {
        let Some(step) = self
            .conversations
            .get(conv_id)
            .and_then(|c| c.steps.iter().find(|s| s.id == step_id))
            .cloned()
        else {
            return json!({ "ok": false, "error": format!("Step \"{step_id}\" not found in conversation \"{conv_id}\".") });
        };
        if step.reverted {
            let steps = self
                .conversations
                .get(conv_id)
                .map(Self::serialize_conv_steps)
                .unwrap_or_else(|| Value::Array(Vec::new()));
            return json!({ "ok": true, "conversationId": conv_id, "revertedCount": 0, "steps": steps });
        }
        if let Err(e) = self.apply_step_rollback(conv_id, &step) {
            return json!({ "ok": false, "error": e });
        }
        if let Some(conv) = self.conversations.get_mut(conv_id) {
            if let Some(s) = conv.steps.iter_mut().find(|x| x.id == step_id) {
                s.reverted = true;
            }
            conv.updated_at = unix_ms();
            let steps = Self::serialize_conv_steps(conv);
            return json!({ "ok": true, "conversationId": conv_id, "revertedCount": 1, "steps": steps });
        }
        json!({ "ok": false, "error": "Conversation missing." })
    }
}

pub async fn request_human_approval(
    state: &SharedState,
    action: &str,
    detail: &str,
    reason: &str,
    command_prefix: &str,
) -> bool {
    let (id, rx) = {
        let mut st = state.lock().unwrap();
        if st.control_tx.is_none() {
            return false;
        }
        let id = st.next_approval_id;
        st.next_approval_id += 1;
        let (tx, rx) = oneshot::channel();
        st.pending_approvals.insert(id, tx);
        let detail_preview: String = detail
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        st.append_request_log(&format!(
            "[APPROVAL] {} waiting for user: {action}: {detail_preview}\n",
            format_iso_utc(unix_ms())
        ));
        let sent = st.send_ipc(json!({
            "type": "approval-request",
            "id": id,
            "action": action,
            "detail": detail,
            "reason": reason,
            "commandPrefix": command_prefix,
        }));
        if !sent {
            st.pending_approvals.remove(&id);
            return false;
        }
        (id, rx)
    };

    let asked_at = Instant::now();
    let approved = match tokio::time::timeout(Duration::from_millis(APPROVAL_TIMEOUT_MS), rx).await {
        Ok(Ok(val)) => val,
        _ => {
            let mut st = state.lock().unwrap();
            st.pending_approvals.remove(&id);
            st.send_ipc(json!({ "type": "approval-cancel", "id": id }));
            false
        }
    };
    {
        let mut st = state.lock().unwrap();
        let ms = asked_at.elapsed().as_millis();
        st.append_request_log(&format!(
            "[APPROVAL] {} {} after {}ms: {action}\n",
            format_iso_utc(unix_ms()),
            if approved { "approved" } else { "denied/timed out" },
            ms
        ));
    }
    approved
}

pub async fn gate(
    state: &SharedState,
    call_gate: &mut ToolCallGate,
    kind: &str,
    action: &str,
    detail: &str,
    reason: &str,
    regenerable: bool,
) -> Result<(), String> {
    if call_gate.approved {
        return Ok(());
    }
    let (mode, allowlisted) = {
        let st = state.lock().unwrap();
        let is_cmd_kind = matches!(kind, "command" | "job" | "delete-shell" | "git-destructive");
        let allowlisted = is_cmd_kind && is_command_allowlisted(detail, &st.allowed_command_prefixes);
        (st.approval_mode, allowlisted)
    };
    if !needs_approval(mode, kind, regenerable) {
        return Ok(());
    }
    if allowlisted {
        call_gate.approved = true;
        state
            .lock()
            .unwrap()
            .log_info(&format!("Auto-approved via allowlist: {action} {detail}"));
        return Ok(());
    }
    let is_cmd_kind = matches!(kind, "command" | "job" | "delete-shell" | "git-destructive");
    let suggest_prefix = if is_cmd_kind {
        extract_command_prefix(detail)
    } else {
        String::new()
    };
    let approved = request_human_approval(state, action, detail, reason, &suggest_prefix).await;
    if !approved {
        return Err(format!("Permission denied by user ({action}: {detail})."));
    }
    call_gate.approved = true;
    state.lock().unwrap().log_info(&format!(
        "Approved by user [{}]: {action} {detail}",
        mode.as_str()
    ));
    Ok(())
}

pub async fn enforce_command_policy(
    state: &SharedState,
    call_gate: &mut ToolCallGate,
    cmd: &str,
    is_job: bool,
) -> Result<(), String> {
    let verdict = classify_command(cmd);
    if verdict.level == CommandLevel::Block {
        let why = verdict.reason.unwrap_or("violates safety policy");
        state
            .lock()
            .unwrap()
            .log_info(&format!("Policy BLOCKED command ({why}): {cmd}"));
        return Err(format!(
            "Security Violation: Command blocked by Latch safety policy because it {why}. Command: {cmd}"
        ));
    }
    let action = if is_job {
        "Start background job"
    } else {
        "Run command"
    };
    if verdict.level == CommandLevel::Confirm {
        let regenerable = verdict.kinds.len() == 1
            && verdict.kinds[0] == "delete-shell"
            && is_regenerable_delete(cmd);
        let mode = state.lock().unwrap().approval_mode;
        // Prioritize non-allowlistable high-risk categories (secret, delete-other) so an
        // allowlisted prefix on delete-shell/git-destructive can never bypass secret approval.
        let mut ordered_kinds = verdict.kinds.clone();
        ordered_kinds.sort_by_key(|k| match *k {
            "secret" => 0,
            "delete-other" => 1,
            "git-destructive" => 2,
            "delete-shell" => 3,
            _ => 4,
        });
        for kind in ordered_kinds {
            if needs_approval(mode, kind, regenerable) {
                return gate(
                    state,
                    call_gate,
                    kind,
                    action,
                    cmd,
                    verdict.reason.unwrap_or("requires approval"),
                    regenerable,
                )
                .await;
            }
        }
        return Ok(());
    }
    gate(
        state,
        call_gate,
        if is_job { "job" } else { "command" },
        action,
        cmd,
        if is_job {
            "starts a long-running process"
        } else {
            "runs a shell command"
        },
        false,
    )
    .await
}
