use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command as TokioCommand;
use tokio::sync::{mpsc, oneshot};
use latch_mcp::intel::{
    enforce_snapshot_budget, prune_orphan_snapshots, MAX_CONV_SNAPSHOT_BYTES,
    MAX_TOTAL_SNAPSHOT_BYTES,
};
use latch_mcp::sandbox::{
    assert_writable, atomic_write_file, get_forbidden_sandbox_reason, is_inside_folders,
    normalize_lexical, prune_trash_dir, realpath_clean, TRASH_MAX_AGE_MS, TRASH_MAX_BYTES,
};
use latch_protocol::AppSettings;

use crate::lan_server::hash_password;
use crate::notifier::{NotifierHandle, NotifyRequest};
use crate::storage::{
    collect_checkpoints_for_folder, delete_checkpoint_file, delete_conversation_snapshots,
    discover_project_rules, discover_skills, find_free_port, generate_auth_token,
    generate_conversation_id, generate_uuid_v4, get_cached_folder_git,
    get_cached_folder_git_map, get_checkpoint_detail, is_port_available, load_step_snapshot,
    read_skill_detail, refresh_folder_git_cache, resolve_latch_home, resolve_path_string,
    sanitize_instance_name, save_checkpoint_content, save_project_rule_file,
    save_slim_step_snapshot, unix_ms,
};
use crate::tunnels::{
    build_tailscale_public_url_with_path, cleanup_stale_tailscale_funnel_paths,
    ensure_cloudflared_binary, find_tailscale_binary, generate_random_tailscale_path,
    get_tailscale_status, rotate_tailscale_hostname, sanitize_tailscale_path,
    spawn_cloudflare_tunnel, spawn_tailscale_tunnel, ActiveTunnel, TunnelCallback,
    TunnelCallbackEvent, TAILSCALE_HTTPS_PORTS,
};

const CMD_INLINE_OUTPUT_LIMIT: usize = 8192;
const CMD_MAX_OUTPUT_CHARS: usize = 60_000;
const MAX_EXITED_COMMANDS: usize = 50;
const MAX_HISTORY_ENTRIES: usize = 300;
const ORPHAN_SNAPSHOT_GRACE_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StorageHygieneReport {
    pub orphan_snapshot_dirs_removed: usize,
    pub orphan_snapshot_bytes_freed: u64,
    pub budget_snapshot_files_removed: usize,
    pub budget_snapshot_bytes_freed: u64,
    pub trash_entries_removed: usize,
    pub trash_bytes_freed: u64,
}

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_LOG_SEQ: AtomicU64 = AtomicU64::new(1);
static INST_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub enum CoreEvent {
    InstanceUpdated(Value),
    InstanceLog {
        instance_id: String,
        entry: Value,
    },
    CommandOutput {
        instance_id: String,
        cmd_id: String,
        chunk: String,
        output_length: usize,
    },
    InstanceDeleted(String),
    ArchiveUpdated(Vec<Value>),
    LinkRegenerated(Value),
    GlobalStatus(String),
    FocusInstance {
        instance_id: String,
        approval_id: Option<Value>,
    },
}

pub type EventSink = Arc<dyn Fn(CoreEvent) + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstanceConfig {
    pub id: String,
    pub name: String,
    pub project_dir: String,
    pub folders: Vec<String>,
    pub disabled_folders: Vec<String>,
    pub port: u16,
    pub auth_token: String,
    pub token_rotated_at: u64,
    pub approval_mode: String,
    pub tunnel_provider: String,
    pub tailscale_https_port: u16,
    pub tailscale_path_prefix: String,
    pub tunnel_mode: String,
    pub tunnel_token: String,
    pub fixed_public_url: String,
    pub last_public_url: String,
    pub pinned_conversation_ids: Vec<String>,
    pub pinned_conversation_id: String,
    pub allowed_commands: Vec<String>,
    pub custom_instructions: Vec<Value>,
    pub auto_start: bool,
    pub created_at: u64,
}

impl Default for InstanceConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: "Latch".to_string(),
            project_dir: String::new(),
            folders: Vec::new(),
            disabled_folders: Vec::new(),
            port: 3737,
            auth_token: String::new(),
            token_rotated_at: 0,
            approval_mode: "default".to_string(),
            tunnel_provider: "cloudflare".to_string(),
            tailscale_https_port: 0,
            tailscale_path_prefix: String::new(),
            tunnel_mode: "quick".to_string(),
            tunnel_token: String::new(),
            fixed_public_url: String::new(),
            last_public_url: String::new(),
            pinned_conversation_ids: Vec::new(),
            pinned_conversation_id: String::new(),
            allowed_commands: Vec::new(),
            custom_instructions: Vec::new(),
            auto_start: true,
            created_at: 0,
        }
    }
}

struct RunningProc {
    pid: Option<u32>,
    control_tx: mpsc::UnboundedSender<Value>,
}

struct InstanceRuntime {
    config: InstanceConfig,
    server_status: String,
    tunnel_status: String,
    public_url: String,
    error_message: String,
    tunnel_action_url: String,
    live_activity: Option<Value>,
    logs: Vec<Value>,
    change_log: HashMap<String, Value>,
    history: Vec<Value>,
    conversations: HashMap<String, Value>,
    context_usage: Value,
    commands: HashMap<String, Value>,
    cleared_command_ids: HashSet<String>,
    approvals: Vec<Value>,
    server_restarts: u32,
    server_started_at: u64,
    proc_gen: u64,
    running: Option<RunningProc>,
    tunnel: Option<ActiveTunnel>,
    previous_public_url_on_boot: String,
    checked_link_regen_on_boot: bool,
}

impl InstanceRuntime {
    fn active_folders(&self) -> Vec<String> {
        let all = if self.config.folders.is_empty() {
            if self.config.project_dir.is_empty() {
                Vec::new()
            } else {
                vec![self.config.project_dir.clone()]
            }
        } else {
            self.config.folders.clone()
        };
        let disabled: HashSet<String> = self
            .config
            .disabled_folders
            .iter()
            .map(|f| resolve_path_string(f).to_lowercase())
            .collect();
        let active: Vec<String> = all
            .iter()
            .filter(|f| !disabled.contains(&resolve_path_string(f).to_lowercase()))
            .cloned()
            .collect();
        if active.is_empty() {
            all.into_iter().take(1).collect()
        } else {
            active
        }
    }

    fn send_control(&self, msg: Value) -> bool {
        if let Some(proc) = &self.running {
            proc.control_tx.send(msg).is_ok()
        } else {
            false
        }
    }
}

struct ManagerState {
    settings: AppSettings,
    instances: HashMap<String, InstanceRuntime>,
    instance_order: Vec<String>,
    archived: Vec<Value>,
    pending_reverts: HashMap<u64, oneshot::Sender<Value>>,
    is_shutting_down: bool,
}

struct InstanceManagerInner {
    rt_handle: tokio::runtime::Handle,
    latch_home: PathBuf,
    context_store_dir: PathBuf,
    cloudflared_bin_dir: PathBuf,
    server_script_path: Option<PathBuf>,
    default_brand_icon: String,
    tunnels_enabled: AtomicBool,
    tunnel_health_interval_sec: Arc<AtomicU32>,
    notifier: Mutex<Option<NotifierHandle>>,
    event_sink: Option<EventSink>,
    state: Mutex<ManagerState>,
}

#[derive(Clone)]
pub struct InstanceManager {
    inner: Arc<InstanceManagerInner>,
}

impl InstanceManager {
    pub fn new(
        rt_handle: tokio::runtime::Handle,
        latch_home: Option<PathBuf>,
        _asset_root: Option<&Path>,
        default_brand_icon: String,
        event_sink: Option<EventSink>,
    ) -> Self {
        let is_default_home = latch_home.is_none();
        let home = latch_home.unwrap_or_else(resolve_latch_home);
        if is_default_home {
            let _ = crate::storage::migrate_legacy_home_if_needed(&home, None);
        }
        let context_store_dir = std::env::var("LATCH_CONTEXT_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("context"));

        let _ = fs::create_dir_all(&home);
        let _ = fs::create_dir_all(home.join("gui-history"));
        let _ = fs::create_dir_all(home.join("gui-conversations"));
        let _ = fs::create_dir_all(&context_store_dir);
        let cloudflared_bin_dir = home.join("bin");
        let _ = fs::create_dir_all(&cloudflared_bin_dir);

        let settings = load_settings_from_disk(&home);
        let archived = load_archived_from_disk(&home);
        let (instances, instance_order) =
            load_instances_from_disk(&home, &context_store_dir, &settings);

        let tunnels_on = !cfg!(test)
            && std::env::var("LATCH_NO_TUNNELS").ok().as_deref() != Some("1");
        let health_sec = settings.tunnel_health_interval_sec.min(3600);

        let mgr = Self {
            inner: Arc::new(InstanceManagerInner {
                rt_handle: rt_handle.clone(),
                latch_home: home,
                context_store_dir,
                cloudflared_bin_dir,
                server_script_path: None,
                default_brand_icon,
                tunnels_enabled: AtomicBool::new(tunnels_on),
                tunnel_health_interval_sec: Arc::new(AtomicU32::new(health_sec)),
                notifier: Mutex::new(None),
                event_sink,
                state: Mutex::new(ManagerState {
                    settings,
                    instances,
                    instance_order,
                    archived,
                    pending_reverts: HashMap::new(),
                    is_shutting_down: false,
                }),
            }),
        };

        // Non-blocking startup storage hygiene: prune orphan snapshots, enforce global snapshot
        // budget, and prune expired/oversized trash even when no MCP instance is running.
        if !cfg!(test) {
            let mgr_hygiene = mgr.clone();
            rt_handle.spawn(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let shutting_down = mgr_hygiene
                    .inner
                    .state
                    .lock()
                    .map(|st| st.is_shutting_down)
                    .unwrap_or(true);
                if shutting_down {
                    return;
                }
                let _ = tokio::task::spawn_blocking(move || {
                    mgr_hygiene.run_storage_hygiene(ORPHAN_SNAPSHOT_GRACE_MS)
                })
                .await;
            });
        }

        mgr
    }

    pub fn run_storage_hygiene(&self, grace_ms: u64) -> StorageHygieneReport {
        let active_ids = {
            let st = self.inner.state.lock().unwrap();
            collect_active_conversation_ids(&st.instances, None)
        };
        let now = unix_ms();
        let (orphan_dirs, orphan_bytes) =
            prune_orphan_snapshots(&self.inner.latch_home, &active_ids, now, grace_ms);
        let (budget_files, budget_bytes, _remaining) = enforce_snapshot_budget(
            &self.inner.latch_home,
            "",
            None,
            MAX_CONV_SNAPSHOT_BYTES,
            MAX_TOTAL_SNAPSHOT_BYTES,
        );
        let trash = prune_trash_dir(&self.inner.latch_home, now, TRASH_MAX_AGE_MS, TRASH_MAX_BYTES);
        StorageHygieneReport {
            orphan_snapshot_dirs_removed: orphan_dirs,
            orphan_snapshot_bytes_freed: orphan_bytes,
            budget_snapshot_files_removed: budget_files,
            budget_snapshot_bytes_freed: budget_bytes,
            trash_entries_removed: trash.removed_entries,
            trash_bytes_freed: trash.freed_bytes,
        }
    }

    pub fn rt_handle(&self) -> &tokio::runtime::Handle {
        &self.inner.rt_handle
    }

    pub fn set_tunnels_enabled(&self, enabled: bool) {
        self.inner.tunnels_enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn set_lan_password(&self, password: &str) -> Result<Value, String> {
        let trimmed = password.trim();
        let hash = if trimmed.is_empty() {
            String::new()
        } else {
            hash_password(trimmed)?
        };
        let (updated, _) = self.update_settings(json!({ "lanControlPasswordHash": hash }), false);
        Ok(updated)
    }

    pub fn latch_home(&self) -> &Path {
        &self.inner.latch_home
    }

    pub fn broadcast_reset_external_mcp_auth(&self, url: &str) {
        if let Ok(st) = self.inner.state.lock() {
            for inst in st.instances.values() {
                inst.send_control(json!({
                    "type": "reset-external-mcp-auth",
                    "url": url,
                }));
            }
        }
    }

    pub fn reconcile_commands(&self, id: Option<&str>) {
        if let Ok(st) = self.inner.state.lock() {
            if let Some(target_id) = id {
                if let Some(inst) = st.instances.get(target_id) {
                    inst.send_control(json!({ "type": "reconcile-jobs" }));
                }
            } else {
                for inst in st.instances.values() {
                    inst.send_control(json!({ "type": "reconcile-jobs" }));
                }
            }
        }
    }

    pub fn set_notifier(&self, notifier: NotifierHandle) {
        let settings = self.get_settings_struct();
        notifier.update_settings(settings);
        if let Ok(mut guard) = self.inner.notifier.lock() {
            *guard = Some(notifier);
        }
    }

    pub fn get_notifier(&self) -> Option<NotifierHandle> {
        self.inner.notifier.lock().ok().and_then(|g| g.clone())
    }

    pub fn get_settings_struct(&self) -> AppSettings {
        self.inner
            .state
            .lock()
            .map(|st| st.settings.clone())
            .unwrap_or_default()
    }

    pub fn effective_brand_icon(&self) -> String {
        let custom = self.get_settings_struct().brand_icon;
        if !custom.trim().is_empty() {
            custom
        } else {
            self.inner.default_brand_icon.clone()
        }
    }

    pub fn resolved_theme(&self) -> &'static str {
        if self
            .get_settings_struct()
            .theme
            .eq_ignore_ascii_case("light")
        {
            "light"
        } else {
            "dark"
        }
    }

    pub fn get_settings_json(&self) -> Value {
        let s = self.get_settings_struct();
        let mut val = serde_json::to_value(&s).unwrap_or_else(|_| json!({}));
        if let Some(obj) = val.as_object_mut() {
            obj.insert(
                "hasLanPassword".to_string(),
                json!(!s.lan_control_password_hash.is_empty()),
            );
            obj.insert(
                "effectiveBrandIcon".to_string(),
                json!(self.effective_brand_icon()),
            );
        }
        val
    }

    pub fn update_settings(&self, patch: Value, apply_mode_to_existing: bool) -> (Value, bool) {
        let (updated_settings, theme_changed, mode_ids) = {
            let mut st = self.inner.state.lock().unwrap();
            let prev_theme = st.settings.theme.clone();
            if let Ok(mut cur) = serde_json::to_value(&st.settings) {
                if let (Some(cur_obj), Some(patch_obj)) = (cur.as_object_mut(), patch.as_object()) {
                    for (k, v) in patch_obj {
                        if k != "hasLanPassword" && k != "effectiveBrandIcon" {
                            cur_obj.insert(k.clone(), v.clone());
                        }
                    }
                    if let Ok(mut next) = serde_json::from_value::<AppSettings>(cur) {
                        next.ui_scale = next.ui_scale.clamp(80, 135);
                        next.max_log_lines = next.max_log_lines.clamp(50, 5000);
                        next.tunnel_health_interval_sec = next.tunnel_health_interval_sec.min(3600);
                        next.brand_icon = sanitize_brand_icon(&next.brand_icon);
                        self.inner
                            .tunnel_health_interval_sec
                            .store(next.tunnel_health_interval_sec, Ordering::Relaxed);
                        let log_cap = next.max_log_lines as usize;
                        for inst in st.instances.values_mut() {
                            if inst.logs.len() > log_cap {
                                let excess = inst.logs.len() - log_cap;
                                inst.logs.drain(0..excess);
                            }
                        }
                        st.settings = next;
                    }
                }
            }
            save_settings_to_disk(&self.inner.latch_home, &st.settings);

            // Broadcast live settings to running MCP servers
            let brand_icon = if !st.settings.brand_icon.trim().is_empty() {
                st.settings.brand_icon.clone()
            } else {
                self.inner.default_brand_icon.clone()
            };
            let s = st.settings.clone();
            for inst in st.instances.values() {
                inst.send_control(json!({
                    "type": "update-browser-settings",
                    "enabled": s.enable_browser_tool,
                    "allowExternalUrls": s.browser_allow_external_urls,
                    "resolution": s.screenshot_resolution
                }));
                inst.send_control(json!({
                    "type": "update-harness-settings",
                    "autoCheckpointSec": s.auto_checkpoint_sec
                }));
                inst.send_control(json!({
                    "type": "update-external-mcps",
                    "externalMcps": s.external_mcps
                }));
                inst.send_control(json!({
                    "type": "update-branding",
                    "brandTitle": s.brand_title,
                    "brandIcon": brand_icon
                }));
                inst.send_control(json!({
                    "type": "update-context-settings",
                    "budgetTokens": s.context_budget_tokens,
                    "warnPct": s.context_warn_pct,
                    "urgentPct": s.context_urgent_pct,
                    "imageTokens": s.context_image_tokens,
                    "idleResetMinutes": s.context_idle_reset_min,
                    "listDirMaxPerFolder": s.list_dir_max_per_folder
                }));
                inst.send_control(json!({
                    "type": "update-skill-dirs",
                    "dirs": s.extra_skill_dirs
                }));
                inst.send_control(json!({
                    "type": "update-instructions",
                    "appInstructions": s.app_system_instructions,
                    "instanceInstructions": inst.config.custom_instructions
                }));
                inst.send_control(json!({
                    "type": "update-tool-hints",
                    "relaxedToolHints": s.relaxed_tool_hints
                }));
                inst.send_control(json!({
                    "type": "update-disabled-intel",
                    "disabledSkills": s.disabled_skills,
                    "disabledRules": s.disabled_rules
                }));
            }

            let ids = if apply_mode_to_existing {
                st.instance_order.clone()
            } else {
                Vec::new()
            };
            (st.settings.clone(), st.settings.theme != prev_theme, ids)
        };

        if let Some(n) = self.get_notifier() {
            n.update_settings(updated_settings.clone());
        }

        if apply_mode_to_existing {
            for id in mode_ids {
                let _ = self.set_approval_mode(&id, &updated_settings.default_approval_mode);
            }
        }

        (self.get_settings_json(), theme_changed)
    }

    fn schedule_git_refresh(&self, targets: Vec<(String, Vec<String>)>) {
        if cfg!(test) || targets.is_empty() {
            return;
        }
        let mgr = self.clone();
        self.inner.rt_handle.spawn(async move {
            let changed_ids = tokio::task::spawn_blocking(move || {
                let mut changed = Vec::new();
                for (inst_id, folders) in targets {
                    if refresh_folder_git_cache(&folders, false) {
                        changed.push(inst_id);
                    }
                }
                changed
            })
            .await
            .unwrap_or_default();

            for inst_id in changed_ids {
                if let Some(ser) = mgr.get_instance(&inst_id) {
                    mgr.emit(CoreEvent::InstanceUpdated(ser));
                }
            }
        });
    }

    pub fn list_instances(&self) -> Vec<Value> {
        let (list, git_targets) = {
            let st = self.inner.state.lock().unwrap();
            let mut list = Vec::new();
            let mut targets = Vec::new();
            for id in &st.instance_order {
                if let Some(inst) = st.instances.get(id) {
                    list.push(serialize_instance(inst, &self.inner.context_store_dir, false));
                    if !inst.config.folders.is_empty() {
                        targets.push((id.clone(), inst.config.folders.clone()));
                    }
                }
            }
            (list, targets)
        };
        self.schedule_git_refresh(git_targets);
        list
    }

    pub fn get_instance(&self, id: &str) -> Option<Value> {
        let st = self.inner.state.lock().unwrap();
        st.instances
            .get(id)
            .map(|inst| serialize_instance(inst, &self.inner.context_store_dir, false))
    }

    pub fn add_instance(&self, opts: &Value) -> Result<Value, String> {
        let mut raw_list: Vec<String> = Vec::new();
        if let Some(arr) = opts.get("folders").and_then(Value::as_array) {
            for item in arr {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    raw_list.push(s.to_string());
                }
            }
        }
        if let Some(pd) = opts
            .get("projectDir")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let resolved_pd = resolve_path_string(pd);
            if !raw_list
                .iter()
                .any(|f| resolve_path_string(f).eq_ignore_ascii_case(&resolved_pd))
            {
                raw_list.insert(0, pd.to_string());
            }
        }
        if raw_list.is_empty() {
            return Err("Please attach at least one existing folder.".to_string());
        }

        let mut resolved_folders: Vec<String> = Vec::new();
        for f in raw_list {
            let p = Path::new(&f);
            if !p.is_dir() {
                return Err(format!("Selected folder does not exist or is not a directory: {f}"));
            }
            let real = realpath_clean(p)
                .map_err(|e| format!("Could not resolve folder \"{f}\": {e}"))?;
            if let Some(reason) = get_forbidden_sandbox_reason(&real) {
                return Err(format!(
                    "Security Violation: \"{}\" cannot be used as a project folder ({reason}).",
                    real.display()
                ));
            }
            let resolved = real.to_string_lossy().into_owned();
            if !resolved_folders
                .iter()
                .any(|x| x.eq_ignore_ascii_case(&resolved))
            {
                resolved_folders.push(resolved);
            }
        }

        let resolved_dir = resolved_folders[0].clone();
        let auto_start = opts
            .get("autoStart")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let requested_name = opts
            .get("name")
            .and_then(Value::as_str)
            .map(|s| s.trim().chars().take(120).collect::<String>())
            .unwrap_or_default();
        let requested_mode = opts
            .get("approvalMode")
            .and_then(Value::as_str)
            .map(String::from);

        let (id, serialized) = {
            let mut st = self.inner.state.lock().unwrap();
            let reserved: HashSet<u16> = st.instances.values().map(|i| i.config.port).collect();
            let port = find_free_port(&reserved, st.settings.base_port);
            let existing_names: Vec<String> =
                st.instances.values().map(|i| i.config.name.clone()).collect();
            let instance_name = if !requested_name.is_empty() {
                requested_name
            } else {
                sanitize_instance_name(&resolved_dir, &existing_names)
            };
            let mode = requested_mode
                .filter(|m| matches!(m.as_str(), "default" | "auto" | "review" | "turbo"))
                .unwrap_or_else(|| st.settings.default_approval_mode.clone());
            let now = unix_ms();
            let id = generate_uuid_v4();
            let cfg = InstanceConfig {
                id: id.clone(),
                name: instance_name.clone(),
                project_dir: resolved_dir.clone(),
                folders: resolved_folders.clone(),
                disabled_folders: Vec::new(),
                port,
                auth_token: generate_auth_token(),
                token_rotated_at: now,
                approval_mode: mode,
                tunnel_provider: st.settings.default_tunnel_provider.clone(),
                auto_start: true,
                created_at: now,
                ..InstanceConfig::default()
            };
            let mut rt = create_runtime_state(cfg, &st.settings);
            let extra = resolved_folders.len().saturating_sub(1);
            let extra_suffix = if extra > 0 {
                format!(
                    " (+{extra} attached folder{})",
                    if extra == 1 { "" } else { "s" }
                )
            } else {
                String::new()
            };
            let log_entry = push_log_entry(
                &mut rt,
                "system",
                "info",
                &format!(
                    "Created instance \"{instance_name}\" for {resolved_dir}{extra_suffix} on port {port}"
                ),
                st.settings.max_log_lines as usize,
            );
            let ser = serialize_instance(&rt, &self.inner.context_store_dir, false);
            st.instances.insert(id.clone(), rt);
            st.instance_order.push(id.clone());
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            drop(st);
            if let Some(entry) = log_entry {
                self.emit(CoreEvent::InstanceLog {
                    instance_id: id.clone(),
                    entry,
                });
            }
            self.emit(CoreEvent::InstanceUpdated(ser.clone()));
            (id, ser)
        };

        if auto_start {
            let mgr = self.clone();
            self.inner.rt_handle.spawn(async move {
                let _ = mgr.start_instance(&id, false).await;
            });
        }

        Ok(serialized)
    }

    pub fn rename_instance(&self, id: &str, name: &str) -> Result<Option<Value>, String> {
        let next_name: String = name.trim().chars().take(120).collect();
        if next_name.is_empty() {
            return Err("Instance name cannot be empty.".to_string());
        }
        let mut st = self.inner.state.lock().unwrap();
        let max_logs = st.settings.max_log_lines as usize;
        let Some(inst) = st.instances.get_mut(id) else {
            return Ok(None);
        };
        let mut log_entry = None;
        if inst.config.name != next_name {
            let prev = inst.config.name.clone();
            inst.config.name = next_name.clone();
            log_entry = push_log_entry(
                inst,
                "system",
                "info",
                &format!("Renamed instance \"{prev}\" to \"{next_name}\""),
                max_logs,
            );
        }
        let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
        save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
        drop(st);
        if let Some(entry) = log_entry {
            self.emit(CoreEvent::InstanceLog {
                instance_id: id.to_string(),
                entry,
            });
        }
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Ok(Some(ser))
    }

    pub fn start_all_on_boot(&self) {
        let ids: Vec<String> = {
            let st = self.inner.state.lock().unwrap();
            if !st.settings.auto_resume_on_boot {
                return;
            }
            st.instance_order
                .iter()
                .filter(|id| {
                    st.instances
                        .get(*id)
                        .map(|i| i.config.auto_start)
                        .unwrap_or(false)
                })
                .cloned()
                .collect()
        };
        for id in ids {
            let mgr = self.clone();
            self.inner.rt_handle.spawn(async move {
                let _ = mgr.start_instance(&id, true).await;
            });
        }
    }

    pub async fn start_instance(&self, id: &str, is_boot_resume: bool) -> Result<Value, String> {
        let spawn_prep = {
            let mut st = self.inner.state.lock().unwrap();
            let settings = st.settings.clone();
            let base_port = settings.base_port;
            let max_logs = settings.max_log_lines as usize;
            let reserved: HashSet<u16> = st.instances.values().map(|i| i.config.port).collect();
            let Some(inst) = st.instances.get_mut(id) else {
                return Err("Instance not found".to_string());
            };
            if inst.server_status == "online" || inst.server_status == "starting" {
                return Ok(serialize_instance(
                    inst,
                    &self.inner.context_store_dir,
                    false,
                ));
            }

            inst.config.auto_start = true;
            inst.error_message.clear();
            inst.checked_link_regen_on_boot = !is_boot_resume;
            inst.previous_public_url_on_boot = if is_boot_resume {
                inst.config.last_public_url.clone()
            } else {
                String::new()
            };
            if !is_port_available(inst.config.port) {
                let new_port = find_free_port(&reserved, base_port);
                let _ = push_log_entry(
                    inst,
                    "system",
                    "warn",
                    &format!("Port {} was busy; reassigned to {new_port}", inst.config.port),
                    max_logs,
                );
                inst.config.port = new_port;
            }
            inst.server_status = if inst.server_restarts > 0 {
                "restarting".to_string()
            } else {
                "starting".to_string()
            };
            inst.server_started_at = unix_ms();
            inst.proc_gen = inst.proc_gen.wrapping_add(1);
            inst.cleared_command_ids.clear();
            let gen = inst.proc_gen;
            let cfg = inst.config.clone();
            let active_folders = inst.active_folders();
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            (gen, cfg, active_folders, settings, ser)
        };

        let (gen, cfg, active_folders, settings, ser) = spawn_prep;
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));

        if let Err(err) = self.spawn_server_process(id, gen, &cfg, &active_folders, &settings) {
            let updated = {
                let mut st = self.inner.state.lock().unwrap();
                let max_logs = st.settings.max_log_lines as usize;
                if let Some(inst) = st.instances.get_mut(id) {
                    inst.server_status = "error".to_string();
                    inst.error_message = err.clone();
                    let _ = push_log_entry(inst, "server", "error", &err, max_logs);
                    Some(serialize_instance(inst, &self.inner.context_store_dir, false))
                } else {
                    None
                }
            };
            if let Some(u) = updated {
                self.emit(CoreEvent::InstanceUpdated(u));
            }
            return Err(err);
        }

        if self.inner.tunnels_enabled.load(Ordering::SeqCst) {
            self.start_configured_tunnel(id).await;
        }

        Ok(self.get_instance(id).unwrap_or(ser))
    }

    async fn start_configured_tunnel(&self, id: &str) {
        let prep = {
            let mut st = self.inner.state.lock().unwrap();
            let tailscale_path = st.settings.tailscale_path.clone();
            let used_ts_ports: HashSet<u16> = st
                .instances
                .values()
                .filter(|i| i.config.id != id && i.config.tunnel_provider == "tailscale")
                .map(|i| i.config.tailscale_https_port)
                .filter(|p| TAILSCALE_HTTPS_PORTS.contains(p))
                .collect();
            let Some(inst) = st.instances.get_mut(id) else {
                return;
            };
            inst.tunnel_action_url.clear();
            let old_tunnel = inst.tunnel.take();
            let mut should_save = false;
            if inst.config.tunnel_provider == "tailscale"
                && !TAILSCALE_HTTPS_PORTS.contains(&inst.config.tailscale_https_port)
            {
                let picked = TAILSCALE_HTTPS_PORTS
                    .iter()
                    .copied()
                    .find(|p| !used_ts_ports.contains(p))
                    .unwrap_or(443);
                inst.config.tailscale_https_port = picked;
                should_save = true;
            }
            let cfg = inst.config.clone();
            let base_path = if cfg.tunnel_provider == "tailscale" {
                sanitize_tailscale_path(&cfg.tailscale_path_prefix)
            } else {
                String::new()
            };
            let _ = inst.send_control(json!({
                "type": "update-public-base-path",
                "path": base_path
            }));
            if should_save {
                save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            }
            (old_tunnel, cfg, tailscale_path)
        };

        let (old_tunnel, cfg, tailscale_path) = prep;
        if let Some(t) = old_tunnel {
            t.stop().await;
        }

        let mgr_cb = self.clone();
        let id_cb = id.to_string();
        let callback: TunnelCallback = Arc::new(move |evt| match evt {
            TunnelCallbackEvent::Log { level, message } => {
                mgr_cb.push_log(&id_cb, "tunnel", &level, &message);
            }
            TunnelCallbackEvent::State {
                status,
                url,
                error,
                action_url,
            } => {
                let ser = {
                    let mut st = mgr_cb.inner.state.lock().unwrap();
                    let Some(inst) = st.instances.get_mut(&id_cb) else {
                        return;
                    };
                    inst.tunnel_status = status;
                    if let Some(u) = url {
                        inst.public_url = u;
                    }
                    if let Some(e) = error {
                        inst.error_message = e;
                    }
                    if let Some(au) = action_url {
                        inst.tunnel_action_url = au;
                    }
                    serialize_instance(inst, &mgr_cb.inner.context_store_dir, false)
                };
                mgr_cb.emit(CoreEvent::InstanceUpdated(ser));
            }
            TunnelCallbackEvent::Ready { url } => {
                let (ser, regen_evt) = {
                    let mut st = mgr_cb.inner.state.lock().unwrap();
                    let Some(inst) = st.instances.get_mut(&id_cb) else {
                        return;
                    };
                    inst.public_url = url.clone();
                    inst.tunnel_status = "online".to_string();
                    inst.tunnel_action_url.clear();
                    let mut regen = None;
                    if !inst.checked_link_regen_on_boot {
                        inst.checked_link_regen_on_boot = true;
                        if !inst.previous_public_url_on_boot.is_empty()
                            && inst.previous_public_url_on_boot != url
                        {
                            regen = Some(json!({
                                "instanceId": inst.config.id,
                                "instanceName": inst.config.name,
                                "oldUrl": inst.previous_public_url_on_boot,
                                "newUrl": url,
                                "mcpUrl": format!("{url}/mcp?token={}", inst.config.auth_token)
                            }));
                        }
                    }
                    inst.config.last_public_url = url;
                    let ser = serialize_instance(inst, &mgr_cb.inner.context_store_dir, false);
                    save_instances_to_disk(
                        &mgr_cb.inner.latch_home,
                        &st.instances,
                        &st.instance_order,
                    );
                    (ser, regen)
                };
                mgr_cb.emit(CoreEvent::InstanceUpdated(ser));
                if let Some(info) = regen_evt {
                    mgr_cb.emit(CoreEvent::LinkRegenerated(info));
                }
            }
        });

        let mgr_token = self.clone();
        let id_token = id.to_string();
        let auth_token_fn: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(move || {
            mgr_token
                .inner
                .state
                .lock()
                .ok()
                .and_then(|st| st.instances.get(&id_token).map(|i| i.config.auth_token.clone()))
                .unwrap_or_default()
        });

        if cfg.tunnel_provider == "tailscale" {
            let ts_path_opt = if tailscale_path.trim().is_empty() {
                None
            } else {
                Some(tailscale_path)
            };
            let active = spawn_tailscale_tunnel(
                &self.inner.rt_handle,
                ts_path_opt,
                cfg.port,
                cfg.tailscale_https_port,
                cfg.tailscale_path_prefix.clone(),
                Arc::clone(&self.inner.tunnel_health_interval_sec),
                Arc::clone(&auth_token_fn),
                callback,
            );
            if let Ok(mut st) = self.inner.state.lock() {
                if let Some(inst) = st.instances.get_mut(id) {
                    inst.tunnel = Some(active);
                }
            }
            return;
        }

        // Cloudflare tunnel
        let mgr_status = self.clone();
        let on_status = Arc::new(move |msg: String| {
            mgr_status.emit(CoreEvent::GlobalStatus(msg));
        });
        match ensure_cloudflared_binary(&self.inner.cloudflared_bin_dir, Some(on_status)).await {
            Ok(bin) => {
                let active = spawn_cloudflare_tunnel(
                    &self.inner.rt_handle,
                    bin,
                    cfg.port,
                    cfg.tunnel_mode == "named" && !cfg.tunnel_token.trim().is_empty(),
                    cfg.tunnel_token,
                    cfg.fixed_public_url,
                    auth_token_fn,
                    Arc::clone(&self.inner.tunnel_health_interval_sec),
                    callback,
                );
                if let Ok(mut st) = self.inner.state.lock() {
                    if let Some(inst) = st.instances.get_mut(id) {
                        inst.tunnel = Some(active);
                    }
                }
            }
            Err(err) => {
                let ser_opt = {
                    let mut st = self.inner.state.lock().unwrap();
                    let max_logs = st.settings.max_log_lines as usize;
                    if let Some(inst) = st.instances.get_mut(id) {
                        inst.tunnel_status = "error".to_string();
                        inst.error_message = format!("Cloudflare binary error: {err}");
                        let _ = push_log_entry(inst, "tunnel", "error", &inst.error_message.clone(), max_logs);
                        Some(serialize_instance(inst, &self.inner.context_store_dir, false))
                    } else {
                        None
                    }
                };
                if let Some(ser) = ser_opt {
                    self.emit(CoreEvent::InstanceUpdated(ser));
                }
            }
        }
    }

    pub async fn regenerate_tunnel(&self, id: &str) -> Result<Value, String> {
        let provider_label = {
            let st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get(id) else {
                return Err("Instance not found".to_string());
            };
            if inst.config.tunnel_provider == "tailscale" {
                "Tailscale Funnel"
            } else {
                "Cloudflare tunnel"
            }
        };
        self.push_log(id, "tunnel", "info", &format!("Refreshing {provider_label} URL..."));
        self.start_configured_tunnel(id).await;
        self.get_instance(id)
            .ok_or_else(|| "Instance not found".to_string())
    }

    pub async fn get_tailscale_status(&self) -> Value {
        let custom = self.get_settings_struct().tailscale_path;
        let opt = if custom.trim().is_empty() {
            None
        } else {
            Some(custom.as_str())
        };
        get_tailscale_status(opt).await
    }

    pub async fn rotate_tailscale_hostname(&self, custom_hostname: &str) -> Value {
        let custom_bin = self.get_settings_struct().tailscale_path;
        let opt = if custom_bin.trim().is_empty() {
            None
        } else {
            Some(custom_bin.as_str())
        };
        let res = rotate_tailscale_hostname(opt, custom_hostname).await;
        if res.get("ok").and_then(Value::as_bool) != Some(true) {
            return res;
        }
        let dns_name = res
            .get("dnsName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let hostname = res
            .get("hostname")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let prev_dns = res
            .get("previousDnsName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let _ = self.update_settings(json!({ "tailscaleDomainRotatedAt": unix_ms() }), false);

        let (updated_ids, restart_ids): (Vec<String>, Vec<String>) = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let mut updated = Vec::new();
            let mut to_restart = Vec::new();
            for inst in st.instances.values_mut() {
                if inst.config.tunnel_provider != "tailscale" {
                    continue;
                }
                updated.push(inst.config.id.clone());
                let hp = if inst.config.tailscale_https_port > 0 {
                    inst.config.tailscale_https_port
                } else {
                    443
                };
                let new_url = build_tailscale_public_url_with_path(
                    &dns_name,
                    hp,
                    &inst.config.tailscale_path_prefix,
                );
                if !new_url.is_empty() {
                    inst.config.last_public_url = new_url.clone();
                    if !inst.public_url.is_empty() {
                        inst.public_url = new_url;
                    }
                }
                let _ = push_log_entry(
                    inst,
                    "tunnel",
                    "warn",
                    &format!("Tailscale hostname rotated to \"{hostname}\" ({dns_name})."),
                    max_logs,
                );
                if inst.server_status == "online"
                    || inst.tunnel_status == "online"
                    || inst.tunnel_status == "connecting"
                {
                    to_restart.push(inst.config.id.clone());
                }
            }
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            (updated, to_restart)
        };

        for id in &restart_ids {
            let _ = self.regenerate_tunnel(id).await;
        }
        for id in &updated_ids {
            if let Some(ser) = self.get_instance(id) {
                self.emit(CoreEvent::InstanceUpdated(ser));
            }
        }

        json!({
            "ok": true,
            "hostname": hostname,
            "previousDnsName": prev_dns,
            "dnsName": dns_name,
            "updatedInstanceIds": updated_ids
        })
    }

    pub async fn rotate_tailscale_path(
        &self,
        target_instance_id: Option<&str>,
        custom_path: &str,
    ) -> Value {
        let requested_path = if !custom_path.trim().is_empty() {
            let clean = sanitize_tailscale_path(custom_path);
            if clean.is_empty() {
                return json!({
                    "ok": false,
                    "error": "Invalid URL path. Use letters, numbers, underscores, or hyphens."
                });
            }
            Some(clean)
        } else {
            None
        };

        let custom_bin = self.get_settings_struct().tailscale_path;
        let opt = if custom_bin.trim().is_empty() {
            None
        } else {
            Some(custom_bin.as_str())
        };
        let status = get_tailscale_status(opt).await;
        let dns_name = status
            .get("dnsName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .trim_end_matches('.')
            .to_string();
        let bin_opt = find_tailscale_binary(opt);

        struct PendingPathRotation {
            id: String,
            new_path: String,
            https_port: u16,
            local_port: u16,
            needs_restart: bool,
        }
        struct PreparedPathRotation {
            changes: Vec<PendingPathRotation>,
            first_path: String,
            first_url: String,
        }

        let target_id = target_instance_id.map(str::trim).filter(|s| !s.is_empty());
        let prep: Result<PreparedPathRotation, String> = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let mut existing_paths: HashSet<String> = st
                .instances
                .values()
                .filter(|i| i.config.tunnel_provider == "tailscale")
                .map(|i| sanitize_tailscale_path(&i.config.tailscale_path_prefix))
                .filter(|p| !p.is_empty())
                .collect();

            let target_ids: Vec<String> = if let Some(tid) = target_id {
                match st.instances.get(tid) {
                    Some(inst) if inst.config.tunnel_provider == "tailscale" => {
                        vec![tid.to_string()]
                    }
                    Some(_) => {
                        return json!({
                            "ok": false,
                            "error": "Instance is not using Tailscale Funnel."
                        });
                    }
                    None => {
                        return json!({
                            "ok": false,
                            "error": "Instance not found."
                        });
                    }
                }
            } else {
                st.instance_order
                    .iter()
                    .filter(|id| {
                        st.instances
                            .get(*id)
                            .is_some_and(|i| i.config.tunnel_provider == "tailscale")
                    })
                    .cloned()
                    .collect()
            };

            if target_ids.is_empty() {
                Err("No Tailscale Funnel instances configured.".to_string())
            } else {
                let mut changes = Vec::new();
                let mut first_path = String::new();
                let mut first_url = String::new();
                for id in &target_ids {
                    let Some(inst) = st.instances.get_mut(id) else {
                        continue;
                    };
                    let old_path = sanitize_tailscale_path(&inst.config.tailscale_path_prefix);
                    let new_path = if let Some(ref cp) = requested_path {
                        cp.clone()
                    } else {
                        let mut picked = generate_random_tailscale_path();
                        for _ in 0..8 {
                            if picked != old_path && !existing_paths.contains(&picked) {
                                break;
                            }
                            picked = generate_random_tailscale_path();
                        }
                        picked
                    };
                    existing_paths.insert(new_path.clone());
                    inst.config.tailscale_path_prefix = new_path.clone();
                    let _ = inst.send_control(json!({
                        "type": "update-public-base-path",
                        "path": new_path
                    }));

                    let hp = if TAILSCALE_HTTPS_PORTS.contains(&inst.config.tailscale_https_port) {
                        inst.config.tailscale_https_port
                    } else {
                        443
                    };
                    let new_url = if !dns_name.is_empty() {
                        build_tailscale_public_url_with_path(&dns_name, hp, &new_path)
                    } else {
                        let existing = if !inst.public_url.is_empty() {
                            inst.public_url.as_str()
                        } else {
                            inst.config.last_public_url.as_str()
                        };
                        if let Some(after_scheme) = existing.strip_prefix("https://") {
                            let host_port = after_scheme.split('/').next().unwrap_or("");
                            if !host_port.is_empty() {
                                format!("https://{host_port}{new_path}")
                            } else {
                                String::new()
                            }
                        } else {
                            String::new()
                        }
                    };
                    if !new_url.is_empty() {
                        inst.config.last_public_url = new_url.clone();
                        if !inst.public_url.is_empty() {
                            inst.public_url = new_url.clone();
                        }
                    }
                    let _ = push_log_entry(
                        inst,
                        "tunnel",
                        "warn",
                        &format!(
                            "Tailscale Funnel URL path rotated to \"{new_path}\" (device hostname unchanged)."
                        ),
                        max_logs,
                    );
                    let needs_restart = inst.server_status == "online"
                        || inst.tunnel_status == "online"
                        || inst.tunnel_status == "connecting";
                    if first_path.is_empty() {
                        first_path = new_path.clone();
                        first_url = new_url;
                    }
                    changes.push(PendingPathRotation {
                        id: id.clone(),
                        new_path,
                        https_port: hp,
                        local_port: inst.config.port,
                        needs_restart,
                    });
                }
                save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
                Ok(PreparedPathRotation {
                    changes,
                    first_path,
                    first_url,
                })
            }
        };

        let PreparedPathRotation {
            changes,
            first_path,
            first_url,
        } = match prep {
            Ok(v) => v,
            Err(error) => return json!({ "ok": false, "error": error }),
        };

        let _ = self.update_settings(json!({ "tailscaleDomainRotatedAt": unix_ms() }), false);

        let mut updated_ids = Vec::with_capacity(changes.len());
        for change in &changes {
            updated_ids.push(change.id.clone());
            if change.needs_restart {
                let _ = self.regenerate_tunnel(&change.id).await;
            } else if let Some(ref bin) = bin_opt {
                if !dns_name.is_empty() {
                    cleanup_stale_tailscale_funnel_paths(
                        bin,
                        &dns_name,
                        change.https_port,
                        change.local_port,
                        &change.new_path,
                    )
                    .await;
                }
            }
        }
        let mut first_instance = Value::Null;
        for id in &updated_ids {
            if let Some(ser) = self.get_instance(id) {
                if first_instance.is_null() {
                    first_instance = ser.clone();
                }
                self.emit(CoreEvent::InstanceUpdated(ser));
            }
        }
        let mcp_url = first_instance
            .get("mcpUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        json!({
            "ok": true,
            "pathPrefix": first_path,
            "dnsName": dns_name,
            "publicUrl": first_url,
            "mcpUrl": mcp_url,
            "updatedInstanceIds": updated_ids,
            "instance": first_instance
        })
    }

    fn spawn_server_process(
        &self,
        id: &str,
        gen: u64,
        cfg: &InstanceConfig,
        active_folders: &[String],
        settings: &AppSettings,
    ) -> Result<(), String> {
        let (program, mut args) = resolve_mcp_launch_spec(self.inner.server_script_path.as_deref())?;
        args.extend([
            cfg.project_dir.clone(),
            "--http".to_string(),
            cfg.port.to_string(),
            "--approval-mode".to_string(),
            cfg.approval_mode.clone(),
            "--control-stdio".to_string(),
        ]);

        let mut cmd = TokioCommand::new(&program);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        #[cfg(unix)]
        cmd.process_group(0);

        let pinned_first = cfg
            .pinned_conversation_ids
            .first()
            .cloned()
            .unwrap_or_else(|| cfg.pinned_conversation_id.clone());
        let brand_icon = self.effective_brand_icon();

        cmd.env("LATCH_TOKEN", &cfg.auth_token)
            .env("LATCH_HOME_DIR", &self.inner.latch_home)
            .env(
                "LATCH_PINNED_CONVERSATIONS",
                serde_json::to_string(&cfg.pinned_conversation_ids).unwrap_or_else(|_| "[]".into()),
            )
            .env("LATCH_PINNED_CONVERSATION", pinned_first)
            .env(
                "LATCH_ALLOWED_COMMANDS",
                serde_json::to_string(&cfg.allowed_commands).unwrap_or_else(|_| "[]".into()),
            )
            .env(
                "LATCH_EXTRA_SKILL_DIRS",
                serde_json::to_string(&settings.extra_skill_dirs).unwrap_or_else(|_| "[]".into()),
            )
            .env(
                "LATCH_DISABLED_SKILLS",
                serde_json::to_string(&settings.disabled_skills).unwrap_or_else(|_| "[]".into()),
            )
            .env(
                "LATCH_DISABLED_RULES",
                serde_json::to_string(&settings.disabled_rules).unwrap_or_else(|_| "[]".into()),
            )
            .env("LATCH_APP_INSTRUCTIONS", &settings.app_system_instructions)
            .env(
                "LATCH_INSTANCE_INSTRUCTIONS",
                serde_json::to_string(&cfg.custom_instructions).unwrap_or_else(|_| "[]".into()),
            )
            .env(
                "LATCH_RELAXED_TOOL_HINTS",
                if settings.relaxed_tool_hints { "1" } else { "0" },
            )
            .env("LATCH_CONTEXT_DIR", &self.inner.context_store_dir)
            .env("LATCH_BRAND_TITLE", &settings.brand_title)
            .env("LATCH_BRAND_ICON", brand_icon)
            .env(
                "LATCH_CONTEXT_BUDGET",
                settings.context_budget_tokens.to_string(),
            )
            .env(
                "LATCH_CONTEXT_WARN_PCT",
                settings.context_warn_pct.to_string(),
            )
            .env(
                "LATCH_CONTEXT_URGENT_PCT",
                settings.context_urgent_pct.to_string(),
            )
            .env(
                "LATCH_CONTEXT_IDLE_RESET_MIN",
                settings.context_idle_reset_min.to_string(),
            )
            .env(
                "LATCH_CONTEXT_IMAGE_TOKENS",
                settings.context_image_tokens.to_string(),
            )
            .env(
                "LATCH_LIST_DIR_MAX_PER_FOLDER",
                settings.list_dir_max_per_folder.to_string(),
            )
            .env(
                "LATCH_BROWSER_ENABLED",
                if settings.enable_browser_tool { "1" } else { "0" },
            )
            .env(
                "LATCH_BROWSER_ALLOW_EXTERNAL",
                if settings.browser_allow_external_urls {
                    "1"
                } else {
                    "0"
                },
            )
            .env(
                "LATCH_SCREENSHOT_RESOLUTION",
                &settings.screenshot_resolution,
            )
            .env(
                "LATCH_AUTO_CHECKPOINT_SEC",
                settings.auto_checkpoint_sec.to_string(),
            )
            .env(
                "LATCH_FOLDERS",
                serde_json::to_string(active_folders).unwrap_or_else(|_| "[]".into()),
            )
            .env(
                "LATCH_EXTERNAL_MCPS",
                serde_json::to_string(&settings.external_mcps).unwrap_or_else(|_| "[]".into()),
            )
            .env(
                "LATCH_PUBLIC_BASE_PATH",
                if cfg.tunnel_provider == "tailscale" {
                    sanitize_tailscale_path(&cfg.tailscale_path_prefix)
                } else {
                    String::new()
                },
            );

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn MCP server ({program}): {e}"))?;
        let pid = child.id();
        let stdin = child.stdin.take().ok_or("Failed to attach child stdin")?;
        let stdout = child.stdout.take().ok_or("Failed to attach child stdout")?;
        let stderr = child.stderr.take().ok_or("Failed to attach child stderr")?;

        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
        {
            let mut st = self.inner.state.lock().unwrap();
            if let Some(inst) = st.instances.get_mut(id) {
                if inst.proc_gen != gen {
                    let _ = child.start_kill();
                    return Ok(());
                }
                inst.running = Some(RunningProc {
                    pid,
                    control_tx: tx,
                });
            }
        }

        // Writer task: serializes NDJSON lines to child stdin
        self.inner.rt_handle.spawn(async move {
            let mut writer = stdin;
            while let Some(msg) = rx.recv().await {
                if let Ok(mut line) = serde_json::to_string(&msg) {
                    line.push('\n');
                    if writer.write_all(line.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = writer.flush().await;
                }
            }
        });

        // Stdout NDJSON control reader task
        let mgr_out = self.clone();
        let id_out = id.to_string();
        self.inner.rt_handle.spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(msg) = serde_json::from_str::<Value>(trimmed) {
                    mgr_out.handle_server_message(&id_out, gen, msg);
                } else {
                    mgr_out.push_log(&id_out, "server", "info", trimmed);
                }
            }
        });

        // Stderr log & readiness reader task
        let mgr_err = self.clone();
        let id_err = id.to_string();
        self.inner.rt_handle.spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let became_online = trimmed.to_ascii_lowercase().contains("listening on");
                mgr_err.handle_stderr_line(&id_err, gen, trimmed, became_online);
            }
        });

        // Exit watcher + crash backoff restart task
        let mgr_exit = self.clone();
        let id_exit = id.to_string();
        self.inner.rt_handle.spawn(async move {
            let status = child.wait().await;
            let code = status.ok().and_then(|s| s.code());
            mgr_exit.handle_server_exit(&id_exit, gen, code);
        });

        Ok(())
    }

    fn handle_stderr_line(&self, id: &str, gen: u64, line: &str, listening_hint: bool) {
        let (log_entry, state_update) = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let Some(inst) = st.instances.get_mut(id) else {
                return;
            };
            if inst.proc_gen != gen {
                return;
            }
            let level = if line.starts_with("[401-UNAUTHORIZED]") {
                "warn"
            } else {
                "info"
            };
            let entry = push_log_entry(inst, "server", level, line, max_logs);
            let mut state_ser = None;
            if listening_hint && inst.server_status != "online" {
                inst.server_status = "online".to_string();
                inst.send_control(json!({ "type": "snapshot-request" }));
                let convs: Vec<Value> = inst
                    .conversations
                    .values()
                    .map(|c| {
                        let mut out = c.clone();
                        if let Some(steps) = out
                            .as_object_mut()
                            .and_then(|o| o.get_mut("steps"))
                            .and_then(Value::as_array_mut)
                        {
                            for step in steps.iter_mut() {
                                if let Some(so) = step.as_object_mut() {
                                    so.remove("diff");
                                    so.remove("beforeContent");
                                    so.remove("afterContent");
                                }
                            }
                        }
                        out
                    })
                    .collect();
                inst.send_control(json!({
                    "type": "hydrate-conversations",
                    "conversations": convs
                }));
                state_ser = Some(serialize_instance(inst, &self.inner.context_store_dir, false));
            }
            (entry, state_ser)
        };
        if let Some(entry) = log_entry {
            self.emit(CoreEvent::InstanceLog {
                instance_id: id.to_string(),
                entry,
            });
        }
        if let Some(ser) = state_update {
            self.emit(CoreEvent::InstanceUpdated(ser));
        }
    }

    fn handle_server_exit(&self, id: &str, gen: u64, exit_code: Option<i32>) {
        let (restart_delay_ms, ser_opt, log_entry) = {
            let mut st = self.inner.state.lock().unwrap();
            if st.is_shutting_down {
                return;
            }
            let max_logs = st.settings.max_log_lines as usize;
            let Some(inst) = st.instances.get_mut(id) else {
                return;
            };
            if inst.proc_gen != gen {
                return;
            }
            inst.running = None;
            inst.approvals.clear();
            mark_running_commands_exited(inst, "exited");
            if unix_ms().saturating_sub(inst.server_started_at) > 60_000 {
                inst.server_restarts = 0;
            }
            inst.server_restarts += 1;
            if inst.server_restarts > 6 {
                inst.server_status = "error".to_string();
                let msg = format!(
                    "MCP server crashed repeatedly (exit {}).",
                    exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "signal".to_string())
                );
                inst.error_message = msg.clone();
                let entry = push_log_entry(inst, "server", "error", &msg, max_logs);
                let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
                (None, Some(ser), entry)
            } else {
                let delay = (500u64 << (inst.server_restarts - 1).min(5)).min(10_000);
                inst.server_status = "restarting".to_string();
                let msg = format!(
                    "MCP server exited ({}); restarting in {delay}ms...",
                    exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "signal".to_string())
                );
                let entry = push_log_entry(inst, "server", "warn", &msg, max_logs);
                let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
                (Some(delay), Some(ser), entry)
            }
        };

        if let Some(entry) = log_entry {
            self.emit(CoreEvent::InstanceLog {
                instance_id: id.to_string(),
                entry,
            });
        }
        if let Some(ser) = ser_opt {
            self.emit(CoreEvent::InstanceUpdated(ser));
        }

        if let Some(delay_ms) = restart_delay_ms {
            let mgr = self.clone();
            let id_owned = id.to_string();
            self.inner.rt_handle.spawn(async move {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                let still_restarting = {
                    let st = mgr.inner.state.lock().unwrap();
                    !st.is_shutting_down
                        && st
                            .instances
                            .get(&id_owned)
                            .map(|i| i.proc_gen == gen && i.server_status == "restarting")
                            .unwrap_or(false)
                };
                if still_restarting {
                    let _ = mgr.start_instance(&id_owned, false).await;
                }
            });
        }
    }

    fn handle_server_message(&self, id: &str, gen: u64, msg: Value) {
        let Some(msg_type) = msg.get("type").and_then(Value::as_str) else {
            return;
        };

        match msg_type {
            "approval-request" => {
                let (ser, toast_req) = {
                    let mut st = self.inner.state.lock().unwrap();
                    let s = st.settings.clone();
                    let Some(inst) = st.instances.get_mut(id) else {
                        return;
                    };
                    if inst.proc_gen != gen {
                        return;
                    }
                    let approval_id = msg.get("id").cloned().unwrap_or(json!(0));
                    let action = msg
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("Action")
                        .to_string();
                    let detail = msg
                        .get("detail")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let reason = msg
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let command_prefix = msg
                        .get("commandPrefix")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    inst.approvals.push(json!({
                        "id": approval_id,
                        "action": action,
                        "detail": detail,
                        "reason": reason,
                        "commandPrefix": command_prefix,
                        "receivedAt": unix_ms()
                    }));
                    let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
                    let toast = if s.desktop_notifications_enabled && s.notify_internal_approvals {
                        Some(NotifyRequest {
                            event_id: Some(format!(
                                "internal:{id}:{}",
                                value_to_id_string(&approval_id)
                            )),
                            kind: Some("internal-approval".to_string()),
                            platform: Some("Latch".to_string()),
                            badge: Some("Approval".to_string()),
                            title: Some(format!("{}: {}", inst.config.name, action)),
                            message: Some(if !detail.is_empty() {
                                detail
                            } else if !reason.is_empty() {
                                reason
                            } else {
                                "An AI tool action requires your approval in Latch.".to_string()
                            }),
                            cta_text: Some("Click to open Latch & review".to_string()),
                            instance_id: Some(id.to_string()),
                            approval_id: Some(value_to_id_string(&approval_id)),
                            ..NotifyRequest::default()
                        })
                    } else {
                        None
                    };
                    (ser, toast)
                };
                self.emit(CoreEvent::InstanceUpdated(ser));
                if let (Some(n), Some(req)) = (self.get_notifier(), toast_req) {
                    let _ = n.notify(req);
                }
            }
            "approval-cancel" => {
                let target_id = msg.get("id").cloned().unwrap_or(Value::Null);
                let target_str = value_to_id_string(&target_id);
                let ser = {
                    let mut st = self.inner.state.lock().unwrap();
                    let Some(inst) = st.instances.get_mut(id) else {
                        return;
                    };
                    if inst.proc_gen != gen {
                        return;
                    }
                    inst.approvals
                        .retain(|a| value_to_id_string(a.get("id").unwrap_or(&Value::Null)) != target_str);
                    serialize_instance(inst, &self.inner.context_store_dir, false)
                };
                self.emit(CoreEvent::InstanceUpdated(ser));
                if let Some(n) = self.get_notifier() {
                    let _ = n.dismiss_approval(id, &target_str);
                }
            }
            "approval-mode" => {
                if let Some(mode) = msg.get("mode").and_then(Value::as_str) {
                    let ser = {
                        let mut st = self.inner.state.lock().unwrap();
                        let Some(inst) = st.instances.get_mut(id) else {
                            return;
                        };
                        inst.config.approval_mode = mode.to_string();
                        let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
                        save_instances_to_disk(
                            &self.inner.latch_home,
                            &st.instances,
                            &st.instance_order,
                        );
                        ser
                    };
                    self.emit(CoreEvent::InstanceUpdated(ser));
                }
            }
            "project-changed" => {
                if let Some(raw_path) = msg.get("path").and_then(Value::as_str) {
                    let resolved = resolve_path_string(raw_path);
                    let (ser, log_entry) = {
                        let mut st = self.inner.state.lock().unwrap();
                        let max_logs = st.settings.max_log_lines as usize;
                        let Some(inst) = st.instances.get_mut(id) else {
                            return;
                        };
                        inst.config.project_dir = resolved.clone();
                        if !inst
                            .config
                            .folders
                            .iter()
                            .any(|f| f.eq_ignore_ascii_case(&resolved))
                        {
                            inst.config.folders.push(resolved.clone());
                        }
                        let entry = push_log_entry(
                            inst,
                            "system",
                            "info",
                            &format!("Project folder switched to {resolved}"),
                            max_logs,
                        );
                        let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
                        save_instances_to_disk(
                            &self.inner.latch_home,
                            &st.instances,
                            &st.instance_order,
                        );
                        (ser, entry)
                    };
                    if let Some(entry) = log_entry {
                        self.emit(CoreEvent::InstanceLog {
                            instance_id: id.to_string(),
                            entry,
                        });
                    }
                    self.emit(CoreEvent::InstanceUpdated(ser));
                }
            }
            "revert-result" => {
                let req_id = msg.get("requestId").and_then(Value::as_u64).unwrap_or(0);
                let ok = msg.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let path_str = msg.get("path").and_then(Value::as_str).unwrap_or("file");
                let remaining = msg.get("remaining").and_then(Value::as_u64).unwrap_or(0);
                let err_str = msg
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("Unknown error");

                let (resolver, ser, log_entry) = {
                    let mut st = self.inner.state.lock().unwrap();
                    let resolver = st.pending_reverts.remove(&req_id);
                    let max_logs = st.settings.max_log_lines as usize;
                    let (ser, entry) = if let Some(inst) = st.instances.get_mut(id) {
                        let entry = if ok {
                            push_log_entry(
                                inst,
                                "system",
                                "info",
                                &format!("Reverted {path_str} ({remaining} snapshots left)"),
                                max_logs,
                            )
                        } else {
                            push_log_entry(
                                inst,
                                "system",
                                "error",
                                &format!("Revert failed for {path_str}: {err_str}"),
                                max_logs,
                            )
                        };
                        inst.send_control(json!({ "type": "snapshot-request" }));
                        (
                            Some(serialize_instance(inst, &self.inner.context_store_dir, false)),
                            entry,
                        )
                    } else {
                        (None, None)
                    };
                    (resolver, ser, entry)
                };
                if let Some(tx) = resolver {
                    let _ = tx.send(msg);
                }
                if let Some(entry) = log_entry {
                    self.emit(CoreEvent::InstanceLog {
                        instance_id: id.to_string(),
                        entry,
                    });
                }
                if let Some(s) = ser {
                    self.emit(CoreEvent::InstanceUpdated(s));
                }
            }
            "revert-conversation-result" => {
                let req_id = msg.get("requestId").and_then(Value::as_u64).unwrap_or(0);
                let ok = msg.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let conv_id = msg
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let (resolver, ser) = {
                    let mut st = self.inner.state.lock().unwrap();
                    let resolver = st.pending_reverts.remove(&req_id);
                    let ser = if let Some(inst) = st.instances.get_mut(id) {
                        if ok {
                            if let Some(steps) = msg.get("steps").cloned() {
                                if let Some(conv) = inst.conversations.get_mut(&conv_id) {
                                    if let Some(obj) = conv.as_object_mut() {
                                        obj.insert("steps".to_string(), steps);
                                        obj.insert("updatedAt".to_string(), json!(unix_ms()));
                                    }
                                }
                                save_conversations_for_instance(&self.inner.latch_home, inst);
                            }
                        }
                        inst.send_control(json!({ "type": "snapshot-request" }));
                        Some(serialize_instance(inst, &self.inner.context_store_dir, false))
                    } else {
                        None
                    };
                    (resolver, ser)
                };
                if let Some(tx) = resolver {
                    let _ = tx.send(msg);
                }
                if let Some(s) = ser {
                    self.emit(CoreEvent::InstanceUpdated(s));
                }
            }
            "agent-activity" => {
                let ser = {
                    let mut st = self.inner.state.lock().unwrap();
                    let Some(inst) = st.instances.get_mut(id) else {
                        return;
                    };
                    inst.live_activity = Some(json!({
                        "active": msg.get("active").and_then(Value::as_bool).unwrap_or(false),
                        "tool": msg.get("tool").and_then(Value::as_str).unwrap_or(""),
                        "detail": msg.get("detail").and_then(Value::as_str).unwrap_or(""),
                        "ts": msg.get("ts").and_then(Value::as_u64).unwrap_or_else(unix_ms)
                    }));
                    serialize_instance(inst, &self.inner.context_store_dir, false)
                };
                self.emit(CoreEvent::InstanceUpdated(ser));
            }
            "context-usage" => {
                if let Some(usage) = msg.get("usage").and_then(Value::as_object) {
                    let ser = {
                        let mut st = self.inner.state.lock().unwrap();
                        let s = st.settings.clone();
                        let Some(inst) = st.instances.get_mut(id) else {
                            return;
                        };
                        let conv_id = msg
                            .get("conversationId")
                            .and_then(Value::as_str)
                            .or_else(|| usage.get("conversationId").and_then(Value::as_str))
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let budget = usage
                            .get("budget")
                            .and_then(Value::as_u64)
                            .unwrap_or(s.context_budget_tokens);
                        let warn_ratio = usage
                            .get("warnRatio")
                            .and_then(Value::as_f64)
                            .unwrap_or((s.context_warn_pct as f64) / 100.0);
                        let urgent_ratio = usage
                            .get("urgentRatio")
                            .and_then(Value::as_f64)
                            .unwrap_or((s.context_urgent_pct as f64) / 100.0);
                        let tokens = usage.get("tokens").and_then(Value::as_u64).unwrap_or(0);
                        let calls = usage.get("calls").and_then(Value::as_u64).unwrap_or(0);
                        let ratio = if budget > 0 {
                            (tokens as f64) / (budget as f64)
                        } else {
                            0.0
                        };

                        let usage_val = json!({
                            "conversationId": conv_id,
                            "tokens": tokens,
                            "calls": calls,
                            "budget": budget,
                            "warnRatio": warn_ratio,
                            "urgentRatio": urgent_ratio,
                            "ratio": ratio,
                            "lastCallAt": if tokens > 0 { unix_ms() } else { 0 }
                        });
                        inst.context_usage = usage_val.clone();
                        if !conv_id.is_empty() {
                            if let Some(conv) = inst.conversations.get_mut(&conv_id) {
                                if let Some(obj) = conv.as_object_mut() {
                                    obj.insert("contextUsage".to_string(), usage_val);
                                }
                                save_conversations_for_instance(&self.inner.latch_home, inst);
                            }
                        }
                        serialize_instance(inst, &self.inner.context_store_dir, false)
                    };
                    self.emit(CoreEvent::InstanceUpdated(ser));
                }
            }
            "snapshot" => {
                let ser = {
                    let mut st = self.inner.state.lock().unwrap();
                    let Some(inst) = st.instances.get_mut(id) else {
                        return;
                    };
                    apply_snapshot(inst, &msg);
                    serialize_instance(inst, &self.inner.context_store_dir, false)
                };
                self.emit(CoreEvent::InstanceUpdated(ser));
            }
            "activity" => {
                self.handle_activity_event(id, &msg);
            }
            _ => {}
        }
    }

    fn handle_activity_event(&self, id: &str, evt: &Value) {
        let kind = evt.get("kind").and_then(Value::as_str).unwrap_or("");
        let now = evt.get("ts").and_then(Value::as_u64).unwrap_or_else(unix_ms);

        let mut emit_state = false;
        let mut cmd_output_event: Option<CoreEvent> = None;
        let mut log_event: Option<Value> = None;

        let ser_opt = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let Some(inst) = st.instances.get_mut(id) else {
                return;
            };

            match kind {
                "file-change" => {
                    let rel_path = evt
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .replace('\\', "/");
                    if !rel_path.is_empty() {
                        let op = evt.get("op").and_then(Value::as_str).unwrap_or("modify");
                        let tool = evt.get("tool").and_then(Value::as_str).unwrap_or("unknown");
                        let added = evt.get("added").cloned().unwrap_or(json!(0));
                        let removed = evt.get("removed").cloned().unwrap_or(json!(0));
                        let is_dir = evt.get("isDir").and_then(Value::as_bool).unwrap_or(false);

                        if let Some(existing) = inst.change_log.get_mut(&rel_path) {
                            if let Some(obj) = existing.as_object_mut() {
                                obj.insert("op".to_string(), json!(op));
                                obj.insert("added".to_string(), added.clone());
                                obj.insert("removed".to_string(), removed.clone());
                                if let Some(tools) =
                                    obj.get_mut("tools").and_then(Value::as_array_mut)
                                {
                                    if !tools.iter().any(|t| t.as_str() == Some(tool)) {
                                        tools.push(json!(tool));
                                    }
                                }
                                if let Some(times) =
                                    obj.get_mut("times").and_then(Value::as_array_mut)
                                {
                                    times.push(json!(now));
                                }
                            }
                        } else {
                            inst.change_log.insert(
                                rel_path.clone(),
                                json!({
                                    "path": rel_path,
                                    "op": op,
                                    "added": added,
                                    "removed": removed,
                                    "tools": [tool],
                                    "times": [now],
                                    "isDir": is_dir
                                }),
                            );
                        }

                        let seq = NEXT_LOG_SEQ.fetch_add(1, Ordering::Relaxed);
                        inst.history.insert(
                            0,
                            json!({
                                "id": format!("{now}-{seq}"),
                                "ts": now,
                                "path": rel_path,
                                "op": op,
                                "tool": tool,
                                "added": added,
                                "removed": removed
                            }),
                        );
                        inst.history.truncate(MAX_HISTORY_ENTRIES);
                        save_history_for_instance(&self.inner.latch_home, inst);
                        emit_state = true;
                    }
                }
                "cmd-start" => {
                    let cmd_id = value_to_id_string(evt.get("id").unwrap_or(&Value::Null));
                    if !cmd_id.is_empty() {
                        inst.cleared_command_ids.remove(&cmd_id);
                        inst.commands.insert(
                            cmd_id.clone(),
                            json!({
                                "id": cmd_id,
                                "command": evt.get("command").and_then(Value::as_str).unwrap_or(""),
                                "cwd": evt.get("cwd").and_then(Value::as_str).unwrap_or(&inst.config.project_dir),
                                "pid": evt.get("pid").cloned().unwrap_or(Value::Null),
                                "background": evt.get("background").and_then(Value::as_bool).unwrap_or(false),
                                "status": "running",
                                "startTime": now,
                                "endTime": Value::Null,
                                "code": Value::Null,
                                "output": ""
                            }),
                        );
                        prune_exited_commands(inst);
                        emit_state = true;
                    }
                }
                "cmd-output" => {
                    let cmd_id = value_to_id_string(evt.get("id").unwrap_or(&Value::Null));
                    let chunk = evt.get("chunk").and_then(Value::as_str).unwrap_or("");
                    if !cmd_id.is_empty() && !chunk.is_empty() {
                        if let Some(cmd) = inst.commands.get_mut(&cmd_id) {
                            let mut combined = cmd
                                .get("output")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            combined.push_str(chunk);
                            if combined.len() > CMD_MAX_OUTPUT_CHARS {
                                let start = combined.len() - CMD_MAX_OUTPUT_CHARS;
                                let safe_start = combined
                                    .char_indices()
                                    .find(|(idx, _)| *idx >= start)
                                    .map(|(idx, _)| idx)
                                    .unwrap_or(0);
                                combined = combined[safe_start..].to_string();
                            }
                            let len = combined.len();
                            if let Some(obj) = cmd.as_object_mut() {
                                obj.insert("output".to_string(), json!(combined));
                            }
                            cmd_output_event = Some(CoreEvent::CommandOutput {
                                instance_id: id.to_string(),
                                cmd_id,
                                chunk: chunk.to_string(),
                                output_length: len,
                            });
                        }
                    }
                }
                "cmd-exit" => {
                    let cmd_id = value_to_id_string(evt.get("id").unwrap_or(&Value::Null));
                    if let Some(cmd) = inst.commands.get_mut(&cmd_id) {
                        if let Some(obj) = cmd.as_object_mut() {
                            obj.insert(
                                "status".to_string(),
                                json!(evt.get("status").and_then(Value::as_str).unwrap_or("exited")),
                            );
                            obj.insert(
                                "code".to_string(),
                                evt.get("code").cloned().unwrap_or(Value::Null),
                            );
                            obj.insert("endTime".to_string(), json!(now));
                        }
                        prune_exited_commands(inst);
                        emit_state = true;
                    }
                }
                "conversation-start" => {
                    if let Some(c) = evt.get("conversation").and_then(Value::as_object) {
                        if let Some(cid) = c.get("id").and_then(Value::as_str) {
                            let title = c.get("title").and_then(Value::as_str).unwrap_or(cid);
                            let folder = c
                                .get("folder")
                                .and_then(Value::as_str)
                                .unwrap_or(&inst.config.project_dir);
                            inst.conversations
                                .entry(cid.to_string())
                                .and_modify(|existing| {
                                    if let Some(obj) = existing.as_object_mut() {
                                        obj.insert("title".to_string(), json!(title));
                                        obj.insert("folder".to_string(), json!(folder));
                                        obj.insert("updatedAt".to_string(), json!(now));
                                    }
                                })
                                .or_insert_with(|| {
                                    json!({
                                        "id": cid,
                                        "title": title,
                                        "folder": folder,
                                        "createdAt": c.get("createdAt").and_then(Value::as_u64).unwrap_or(now),
                                        "updatedAt": now,
                                        "steps": [],
                                        "plan": [],
                                        "latestCheckpointId": "",
                                        "latestShortId": ""
                                    })
                                });
                            save_conversations_for_instance(&self.inner.latch_home, inst);
                            emit_state = true;
                        }
                    }
                }
                "conversation-step" => {
                    if let (Some(c), Some(step)) = (
                        evt.get("conversation").and_then(Value::as_object),
                        evt.get("step").cloned(),
                    ) {
                        if let Some(cid) = c.get("id").and_then(Value::as_str) {
                            let title = c.get("title").and_then(Value::as_str).unwrap_or(cid);
                            let folder = c
                                .get("folder")
                                .and_then(Value::as_str)
                                .unwrap_or(&inst.config.project_dir);
                            let conv = inst
                                .conversations
                                .entry(cid.to_string())
                                .or_insert_with(|| {
                                    json!({
                                        "id": cid,
                                        "title": title,
                                        "folder": folder,
                                        "createdAt": c.get("createdAt").and_then(Value::as_u64).unwrap_or(now),
                                        "updatedAt": now,
                                        "steps": [],
                                        "plan": [],
                                        "latestCheckpointId": "",
                                        "latestShortId": ""
                                    })
                                });
                            if let Some(obj) = conv.as_object_mut() {
                                obj.insert("title".to_string(), json!(title));
                                obj.insert("folder".to_string(), json!(folder));
                                obj.insert("updatedAt".to_string(), json!(now));
                                if let Some(steps) =
                                    obj.get_mut("steps").and_then(Value::as_array_mut)
                                {
                                    steps.push(step);
                                }
                            }
                            save_conversations_for_instance(&self.inner.latch_home, inst);
                            emit_state = true;
                        }
                    }
                }
                "checkpoint-saved" => {
                    if let Some(cp) = evt.get("checkpoint").and_then(Value::as_object) {
                        let cp_id = cp.get("id").and_then(Value::as_str).unwrap_or("");
                        let short_id = cp.get("shortId").and_then(Value::as_str).unwrap_or(cp_id);
                        let title = cp.get("title").and_then(Value::as_str).unwrap_or("Untitled");
                        if let Some(cid) = cp
                            .get("conversationId")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            let folder = cp
                                .get("folder")
                                .and_then(Value::as_str)
                                .unwrap_or(&inst.config.project_dir);
                            let preview = cp
                                .get("summaryPreview")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let conv = inst
                                .conversations
                                .entry(cid.to_string())
                                .or_insert_with(|| {
                                    json!({
                                        "id": cid,
                                        "title": title,
                                        "folder": folder,
                                        "createdAt": now,
                                        "updatedAt": now,
                                        "steps": [],
                                        "plan": [],
                                        "latestCheckpointId": cp_id,
                                        "latestShortId": short_id,
                                        "legacyIds": [],
                                        "summaryPreview": preview
                                    })
                                });
                            if let Some(obj) = conv.as_object_mut() {
                                obj.insert("latestCheckpointId".to_string(), json!(cp_id));
                                obj.insert("latestShortId".to_string(), json!(short_id));
                                if !preview.is_empty() {
                                    obj.insert("summaryPreview".to_string(), json!(preview));
                                }
                                obj.insert("updatedAt".to_string(), json!(now));
                            }
                            save_conversations_for_instance(&self.inner.latch_home, inst);
                        }
                        log_event = push_log_entry(
                            inst,
                            "system",
                            "info",
                            &format!("Updated living context for {short_id}: \"{title}\""),
                            max_logs,
                        );
                        emit_state = true;
                    }
                }
                "plan-updated" => {
                    if let (Some(cid), Some(plan)) = (
                        evt.get("conversationId").and_then(Value::as_str),
                        evt.get("plan").cloned(),
                    ) {
                        if let Some(conv) = inst.conversations.get_mut(cid) {
                            if let Some(obj) = conv.as_object_mut() {
                                obj.insert("plan".to_string(), plan);
                                obj.insert("updatedAt".to_string(), json!(now));
                            }
                            save_conversations_for_instance(&self.inner.latch_home, inst);
                        }
                        emit_state = true;
                    }
                }
                _ => {}
            }

            if emit_state {
                Some(serialize_instance(inst, &self.inner.context_store_dir, false))
            } else {
                None
            }
        };

        if let Some(ev) = cmd_output_event {
            self.emit(ev);
        }
        if let Some(entry) = log_event {
            self.emit(CoreEvent::InstanceLog {
                instance_id: id.to_string(),
                entry,
            });
        }
        if let Some(ser) = ser_opt {
            self.emit(CoreEvent::InstanceUpdated(ser));
        }
    }

    pub async fn stop_instance(&self, id: &str, persist_stopped: bool) -> Option<Value> {
        let (running_proc, active_tunnel, ser, log_entry) = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let inst = st.instances.get_mut(id)?;
            if persist_stopped {
                inst.config.auto_start = false;
            }
            inst.proc_gen = inst.proc_gen.wrapping_add(1);
            let proc = inst.running.take();
            let tun = inst.tunnel.take();
            inst.server_status = "stopped".to_string();
            inst.tunnel_status = "stopped".to_string();
            inst.public_url.clear();
            inst.tunnel_action_url.clear();
            inst.approvals.clear();
            mark_running_commands_exited(inst, "stopped");
            inst.cleared_command_ids.clear();
            save_conversations_for_instance(&self.inner.latch_home, inst);
            let entry = push_log_entry(inst, "system", "info", "Instance stopped.", max_logs);
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            if persist_stopped {
                save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            }
            (proc, tun, ser, entry)
        };

        if let Some(tun) = active_tunnel {
            tun.stop().await;
        }

        if let Some(proc) = running_proc {
            let _ = proc.control_tx.send(json!({ "type": "shutdown" }));
            if let Some(pid) = proc.pid {
                tokio::time::sleep(Duration::from_millis(120)).await;
                kill_pid_tree(pid);
            }
        }

        if let Some(entry) = log_entry {
            self.emit(CoreEvent::InstanceLog {
                instance_id: id.to_string(),
                entry,
            });
        }
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Some(ser)
    }

    pub async fn delete_instance(&self, id: &str) -> bool {
        let _ = self.stop_instance(id, false).await;
        let removed = {
            let mut st = self.inner.state.lock().unwrap();
            let removed_inst = st.instances.remove(id);
            let existed = removed_inst.is_some();
            if let Some(inst) = removed_inst {
                let other_active_ids = collect_active_conversation_ids(&st.instances, None);
                for conv_id in inst.conversations.keys() {
                    if !other_active_ids.contains(conv_id) {
                        delete_conversation_snapshots(&self.inner.latch_home, conv_id);
                    }
                }
                st.instance_order.retain(|x| x != id);
                save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
                if let Some(stem) = safe_instance_file_stem(id) {
                    let _ = fs::remove_file(
                        self.inner.latch_home.join("gui-history").join(format!("{stem}.json")),
                    );
                    let _ = fs::remove_file(
                        self.inner
                            .latch_home
                            .join("gui-conversations")
                            .join(format!("{stem}.json")),
                    );
                }
            }
            existed
        };
        if removed {
            self.emit(CoreEvent::InstanceDeleted(id.to_string()));
        }
        removed
    }

    pub async fn shutdown(&self) {
        let ids: Vec<String> = {
            let mut st = self.inner.state.lock().unwrap();
            st.is_shutting_down = true;
            st.instance_order.clone()
        };
        for id in ids {
            let _ = self.stop_instance(&id, false).await;
        }
    }

    pub fn answer_approval(
        &self,
        id: &str,
        approval_id: &Value,
        approved: bool,
        always_allow_prefix: &str,
    ) -> bool {
        let target_str = value_to_id_string(approval_id);
        let (found, ser, log_entry) = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            let Some(idx) = inst
                .approvals
                .iter()
                .position(|a| value_to_id_string(a.get("id").unwrap_or(&Value::Null)) == target_str)
            else {
                return false;
            };
            let req = inst.approvals.remove(idx);
            let req_id_val = req.get("id").cloned().unwrap_or_else(|| approval_id.clone());
            let expected_prefix = req
                .get("commandPrefix")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let req_prefix = if approved {
                always_allow_prefix.trim()
            } else {
                ""
            };
            // Only persist prefixes that match the pending request's server-generated suggestion.
            let prefix = if !req_prefix.is_empty()
                && !expected_prefix.is_empty()
                && req_prefix.eq_ignore_ascii_case(expected_prefix)
            {
                expected_prefix
            } else {
                ""
            };
            let mut saved_instances = false;
            if !prefix.is_empty()
                && !inst
                    .config
                    .allowed_commands
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(prefix))
            {
                inst.config.allowed_commands.push(prefix.to_string());
                inst.send_control(json!({
                    "type": "update-allowed-commands",
                    "commands": inst.config.allowed_commands
                }));
                saved_instances = true;
            }
            inst.send_control(json!({
                "type": "approval-response",
                "id": req_id_val,
                "approved": approved
            }));
            let action = req
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("Action");
            let detail = req.get("detail").and_then(Value::as_str).unwrap_or("");
            let entry = push_log_entry(
                inst,
                "system",
                if approved { "info" } else { "warn" },
                &format!(
                    "{}: {action} — {detail}",
                    if approved { "APPROVED" } else { "DENIED" }
                ),
                max_logs,
            );
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            if saved_instances {
                save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            }
            (true, ser, entry)
        };
        if found {
            if let Some(n) = self.get_notifier() {
                let _ = n.dismiss_approval(id, &target_str);
            }
            if let Some(entry) = log_entry {
                self.emit(CoreEvent::InstanceLog {
                    instance_id: id.to_string(),
                    entry,
                });
            }
            self.emit(CoreEvent::InstanceUpdated(ser));
        }
        found
    }

    pub fn remove_allowed_command(&self, id: &str, prefix: &str) -> bool {
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            inst.config.allowed_commands.retain(|c| c != prefix);
            inst.send_control(json!({
                "type": "update-allowed-commands",
                "commands": inst.config.allowed_commands
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn set_approval_mode(&self, id: &str, mode: &str) -> Option<Value> {
        if !matches!(mode, "default" | "auto" | "review" | "turbo") {
            return None;
        }
        let (ser, log_entry) = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let inst = st.instances.get_mut(id)?;
            inst.config.approval_mode = mode.to_string();
            inst.send_control(json!({ "type": "set-approval-mode", "mode": mode }));
            let entry = push_log_entry(
                inst,
                "system",
                "info",
                &format!("Approval mode set to \"{mode}\""),
                max_logs,
            );
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            (ser, entry)
        };
        if let Some(entry) = log_entry {
            self.emit(CoreEvent::InstanceLog {
                instance_id: id.to_string(),
                entry,
            });
        }
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Some(ser)
    }

    pub fn set_tunnel_provider(&self, id: &str, provider: &str) -> Option<Value> {
        let clean = if provider == "tailscale" {
            "tailscale"
        } else {
            "cloudflare"
        };
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let inst = st.instances.get_mut(id)?;
            inst.config.tunnel_provider = clean.to_string();
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Some(ser)
    }

    pub async fn revert_file(&self, id: &str, file_path: &str) -> Value {
        let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get(id) else {
                return json!({ "ok": false, "error": "Instance not found." });
            };
            if inst.running.is_none() || inst.server_status != "online" {
                return json!({ "ok": false, "error": "Instance must be running to revert live snapshots." });
            }
            if !inst.send_control(json!({
                "type": "revert-request",
                "path": file_path,
                "requestId": req_id
            })) {
                return json!({ "ok": false, "error": "Failed to send revert request." });
            }
            st.pending_reverts.insert(req_id, tx);
        }

        match tokio::time::timeout(Duration::from_secs(8), rx).await {
            Ok(Ok(res)) => res,
            _ => {
                if let Ok(mut st) = self.inner.state.lock() {
                    st.pending_reverts.remove(&req_id);
                }
                json!({ "ok": false, "error": "Revert request timed out." })
            }
        }
    }

    pub async fn rollback_conversation(
        &self,
        id: &str,
        conversation_id: &str,
        to_step_index: u64,
    ) -> Value {
        let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get(id) else {
                return json!({ "ok": false, "error": "Instance not found." });
            };
            if inst.running.is_none() || inst.server_status != "online" {
                return json!({ "ok": false, "error": "Instance must be running to rollback a conversation." });
            }
            if !inst.send_control(json!({
                "type": "revert-conversation-request",
                "conversationId": conversation_id,
                "toStepIndex": to_step_index,
                "requestId": req_id
            })) {
                return json!({ "ok": false, "error": "Failed to send rollback request." });
            }
            st.pending_reverts.insert(req_id, tx);
        }

        match tokio::time::timeout(Duration::from_secs(10), rx).await {
            Ok(Ok(res)) => res,
            _ => {
                if let Ok(mut st) = self.inner.state.lock() {
                    st.pending_reverts.remove(&req_id);
                }
                json!({ "ok": false, "error": "Conversation rollback timed out." })
            }
        }
    }

    pub async fn revert_single_step(
        &self,
        id: &str,
        conversation_id: &str,
        step_id: &str,
    ) -> Value {
        let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
        let maybe_rx = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get(id) else {
                return json!({ "ok": false, "error": "Instance not found." });
            };
            if inst.running.is_some() && inst.server_status == "online" {
                let (tx, rx) = oneshot::channel();
                if inst.send_control(json!({
                    "type": "revert-step-request",
                    "conversationId": conversation_id,
                    "stepId": step_id,
                    "requestId": req_id
                })) {
                    st.pending_reverts.insert(req_id, tx);
                    Some(rx)
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(rx) = maybe_rx {
            return match tokio::time::timeout(Duration::from_secs(10), rx).await {
                Ok(Ok(res)) => res,
                _ => {
                    if let Ok(mut st) = self.inner.state.lock() {
                        st.pending_reverts.remove(&req_id);
                    }
                    json!({ "ok": false, "error": "Step revert timed out." })
                }
            };
        }

        // Offline fallback using disk step snapshot (strictly confined to active workspace folders)
        let active_paths: Vec<PathBuf> = {
            let st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get(id) else {
                return json!({ "ok": false, "error": "Instance not found." });
            };
            inst.active_folders()
                .into_iter()
                .filter_map(|f| realpath_clean(Path::new(&f)).ok().or_else(|| Some(PathBuf::from(f))))
                .collect()
        };
        let Some(snap) = load_step_snapshot(&self.inner.latch_home, conversation_id, step_id)
        else {
            return json!({ "ok": false, "error": "Disk snapshot not available for this step." });
        };
        let Some(abs_path) = snap.get("absPath").and_then(Value::as_str) else {
            return json!({ "ok": false, "error": "Snapshot missing target path." });
        };
        let norm_abs = normalize_lexical(Path::new(abs_path));
        if !is_inside_folders(&norm_abs, &active_paths) {
            return json!({ "ok": false, "error": "Security Violation: Snapshot path is outside active workspace folders." });
        }
        if let Err(e) = assert_writable(&norm_abs, &active_paths) {
            return json!({ "ok": false, "error": e });
        }
        if let Ok(sym_meta) = fs::symlink_metadata(&norm_abs) {
            if sym_meta.file_type().is_symlink() {
                return json!({ "ok": false, "error": "Security Violation: Refusing to revert through a symbolic link." });
            }
        }
        let mut probe = norm_abs.as_path();
        while !probe.exists() {
            match probe.parent() {
                Some(p) if p != probe => probe = p,
                _ => break,
            }
        }
        let real_probe = match realpath_clean(probe) {
            Ok(p) => p,
            Err(e) => return json!({ "ok": false, "error": format!("Security Violation: Could not verify revert path: {e}") }),
        };
        if !is_inside_folders(&real_probe, &active_paths) {
            return json!({ "ok": false, "error": "Security Violation: Revert path resolves outside active workspace folders." });
        }
        if let Err(e) = assert_writable(&real_probe, &active_paths) {
            return json!({ "ok": false, "error": e });
        }

        let op = snap.get("op").and_then(Value::as_str).unwrap_or("");
        let existed_before = snap
            .get("existedBefore")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if op == "create" && !existed_before {
            if let Ok(meta) = fs::symlink_metadata(&norm_abs) {
                if !meta.file_type().is_symlink() && meta.is_file() {
                    let _ = fs::remove_file(&norm_abs);
                }
            }
        } else if let Some(before) = snap.get("beforeContent").and_then(Value::as_str) {
            if let Err(e) = atomic_write_file(&norm_abs, before, &active_paths) {
                return json!({ "ok": false, "error": e });
            }
        } else {
            return json!({ "ok": false, "error": "Snapshot content exceeded disk limit." });
        }

        let (ser_opt, steps_out) = {
            let mut st = self.inner.state.lock().unwrap();
            if let Some(inst) = st.instances.get_mut(id) {
                let mut steps_val = json!([]);
                if let Some(conv) = inst.conversations.get_mut(conversation_id) {
                    if let Some(obj) = conv.as_object_mut() {
                        if let Some(steps) = obj.get_mut("steps").and_then(Value::as_array_mut) {
                            for s in steps.iter_mut() {
                                if s.get("id").and_then(Value::as_str) == Some(step_id) {
                                    if let Some(so) = s.as_object_mut() {
                                        so.insert("reverted".to_string(), json!(true));
                                    }
                                }
                            }
                            steps_val = Value::Array(steps.clone());
                        }
                        obj.insert("updatedAt".to_string(), json!(unix_ms()));
                    }
                    save_conversations_for_instance(&self.inner.latch_home, inst);
                }
                (
                    Some(serialize_instance(inst, &self.inner.context_store_dir, false)),
                    steps_val,
                )
            } else {
                (None, json!([]))
            }
        };
        if let Some(ser) = ser_opt {
            self.emit(CoreEvent::InstanceUpdated(ser));
        }
        json!({
            "ok": true,
            "conversationId": conversation_id,
            "revertedCount": 1,
            "steps": steps_out
        })
    }

    pub fn clear_logs(&self, id: &str) -> bool {
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            inst.logs.clear();
            serialize_instance(inst, &self.inner.context_store_dir, false)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn delete_history_entry(&self, id: &str, entry_id: &str) -> bool {
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            let before = inst.history.len();
            inst.history
                .retain(|h| h.get("id").and_then(Value::as_str) != Some(entry_id));
            if inst.history.len() == before {
                return false;
            }
            save_history_for_instance(&self.inner.latch_home, inst);
            serialize_instance(inst, &self.inner.context_store_dir, false)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn clear_history(&self, id: &str) -> bool {
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            inst.history.clear();
            save_history_for_instance(&self.inner.latch_home, inst);
            let _ = push_log_entry(inst, "system", "info", "Cleared saved rollback history.", max_logs);
            serialize_instance(inst, &self.inner.context_store_dir, false)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn add_folder_to_instance(&self, id: &str, folder_path: &str) -> Result<Option<Value>, String> {
        let p = Path::new(folder_path);
        if folder_path.trim().is_empty() || !p.is_dir() {
            return Err("Selected folder does not exist or is not a directory.".to_string());
        }
        let real = realpath_clean(p)
            .map_err(|e| format!("Could not resolve folder \"{folder_path}\": {e}"))?;
        if let Some(reason) = get_forbidden_sandbox_reason(&real) {
            return Err(format!(
                "Security Violation: \"{}\" cannot be used as a project folder ({reason}).",
                real.display()
            ));
        }
        let resolved = real.to_string_lossy().into_owned();
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let Some(inst) = st.instances.get_mut(id) else {
                return Ok(None);
            };
            let mut changed = false;
            if !inst
                .config
                .folders
                .iter()
                .any(|f| f.eq_ignore_ascii_case(&resolved))
            {
                inst.config.folders.push(resolved.clone());
                let _ = push_log_entry(
                    inst,
                    "system",
                    "info",
                    &format!("Added workspace folder: {resolved}"),
                    max_logs,
                );
                changed = true;
            }
            let before_dis = inst.config.disabled_folders.len();
            inst.config
                .disabled_folders
                .retain(|f| !f.eq_ignore_ascii_case(&resolved));
            if inst.config.disabled_folders.len() != before_dis {
                changed = true;
            }
            if changed {
                let active = inst.active_folders();
                let active_dir = inst.config.project_dir.clone();
                inst.send_control(json!({
                    "type": "update-folders",
                    "folders": active,
                    "activeFolder": active_dir
                }));
            }
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            if changed {
                save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            }
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Ok(Some(ser))
    }

    pub fn set_folder_enabled(
        &self,
        id: &str,
        folder_path: &str,
        enabled: bool,
    ) -> Result<Option<Value>, String> {
        let resolved = resolve_path_string(folder_path);
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return Ok(None);
            };
            let Some(matched) = inst
                .config
                .folders
                .iter()
                .find(|f| f.eq_ignore_ascii_case(&resolved))
                .cloned()
            else {
                return Err("Folder is not attached to this instance.".to_string());
            };
            let mut force_active = false;
            if !enabled {
                let remaining: Vec<String> = inst
                    .active_folders()
                    .into_iter()
                    .filter(|f| !f.eq_ignore_ascii_case(&resolved))
                    .collect();
                if remaining.is_empty() {
                    return Err("At least one workspace folder must remain enabled.".to_string());
                }
                if !inst
                    .config
                    .disabled_folders
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&resolved))
                {
                    inst.config.disabled_folders.push(matched);
                }
                if inst.config.project_dir.eq_ignore_ascii_case(&resolved) {
                    inst.config.project_dir = remaining[0].clone();
                    force_active = true;
                }
            } else {
                inst.config
                    .disabled_folders
                    .retain(|f| !f.eq_ignore_ascii_case(&resolved));
            }
            let active = inst.active_folders();
            let active_dir = inst.config.project_dir.clone();
            inst.send_control(json!({
                "type": "update-folders",
                "folders": active,
                "activeFolder": active_dir,
                "forceActive": force_active
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Ok(Some(ser))
    }

    pub fn remove_folder_from_instance(
        &self,
        id: &str,
        folder_path: &str,
    ) -> Result<Option<Value>, String> {
        let resolved = resolve_path_string(folder_path);
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return Ok(None);
            };
            if inst.config.folders.len() <= 1 {
                return Err("An instance must have at least one folder.".to_string());
            }
            inst.config
                .folders
                .retain(|f| !f.eq_ignore_ascii_case(&resolved));
            inst.config
                .disabled_folders
                .retain(|f| !f.eq_ignore_ascii_case(&resolved));
            if inst.config.disabled_folders.len() >= inst.config.folders.len()
                && !inst.config.folders.is_empty()
            {
                let first = inst.config.folders[0].clone();
                inst.config
                    .disabled_folders
                    .retain(|f| !f.eq_ignore_ascii_case(&first));
            }
            let active = inst.active_folders();
            let mut force_active = false;
            if inst.config.project_dir.eq_ignore_ascii_case(&resolved)
                || !active
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&inst.config.project_dir))
            {
                inst.config.project_dir = active
                    .first()
                    .or_else(|| inst.config.folders.first())
                    .cloned()
                    .unwrap_or_default();
                force_active = true;
            }
            let active_dir = inst.config.project_dir.clone();
            inst.send_control(json!({
                "type": "update-folders",
                "folders": active,
                "activeFolder": active_dir,
                "forceActive": force_active
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Ok(Some(ser))
    }

    pub fn set_active_folder(&self, id: &str, folder_path: &str) -> Option<Value> {
        let resolved = resolve_path_string(folder_path);
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let inst = st.instances.get_mut(id)?;
            if !inst
                .config
                .folders
                .iter()
                .any(|f| f.eq_ignore_ascii_case(&resolved))
            {
                inst.config.folders.push(resolved.clone());
            }
            inst.config
                .disabled_folders
                .retain(|f| !f.eq_ignore_ascii_case(&resolved));
            inst.config.project_dir = resolved.clone();
            let active = inst.active_folders();
            inst.send_control(json!({
                "type": "update-folders",
                "folders": active,
                "activeFolder": resolved
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Some(ser)
    }

    pub fn regenerate_auth_token(&self, id: &str) -> Result<Value, String> {
        let (ser, log_entry) = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let Some(inst) = st.instances.get_mut(id) else {
                return Err("Instance not found".to_string());
            };
            let next_token = generate_auth_token();
            inst.config.auth_token = next_token.clone();
            inst.config.token_rotated_at = unix_ms();
            inst.send_control(json!({
                "type": "update-auth-token",
                "authToken": next_token
            }));
            let entry = push_log_entry(
                inst,
                "system",
                "warn",
                "Regenerated MCP auth token (previous token invalidated immediately).",
                max_logs,
            );
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            (ser, entry)
        };
        if let Some(entry) = log_entry {
            self.emit(CoreEvent::InstanceLog {
                instance_id: id.to_string(),
                entry,
            });
        }
        self.emit(CoreEvent::InstanceUpdated(ser.clone()));
        Ok(ser)
    }

    pub fn get_rotation_reminder_status(&self) -> Value {
        let st = self.inner.state.lock().unwrap();
        let enabled = st.settings.weekly_rotation_reminder;
        let interval_days = st.settings.rotation_reminder_days.max(1) as u64;
        let interval_ms = interval_days * 24 * 60 * 60 * 1000;
        let now = unix_ms();
        let last_prompt = st.settings.last_rotation_reminder_at;
        let mut due_instances = Vec::new();
        let mut has_tailscale = false;
        for inst in st.instances.values() {
            let rotated = if inst.config.token_rotated_at > 0 {
                inst.config.token_rotated_at
            } else {
                inst.config.created_at.max(1)
            };
            let age_ms = now.saturating_sub(rotated);
            let age_days = age_ms / (24 * 60 * 60 * 1000);
            if inst.config.tunnel_provider == "tailscale" {
                has_tailscale = true;
            }
            if age_ms >= interval_ms {
                due_instances.push(json!({
                    "id": inst.config.id,
                    "name": inst.config.name,
                    "ageDays": age_days,
                    "tokenRotatedAt": rotated,
                    "tunnelProvider": inst.config.tunnel_provider
                }));
            }
        }
        let snoozed = last_prompt > 0 && now.saturating_sub(last_prompt) < interval_ms;
        let due = enabled && !snoozed && !st.instances.is_empty() && !due_instances.is_empty();
        json!({
            "due": due,
            "enabled": enabled,
            "intervalDays": interval_days,
            "dueInstances": due_instances,
            "totalInstances": st.instances.len(),
            "hasTailscale": has_tailscale,
            "tailscaleDomainAgeDays": 0,
            "tailscaleDnsName": ""
        })
    }

    pub fn snooze_rotation_reminder(&self, disable: bool) -> Value {
        let mut patch = json!({ "lastRotationReminderAt": unix_ms() });
        if disable {
            if let Some(obj) = patch.as_object_mut() {
                obj.insert("weeklyRotationReminder".to_string(), json!(false));
            }
        }
        self.update_settings(patch, false).0
    }

    pub async fn perform_scheduled_rotation(&self, opts: &Value) -> Value {
        let rotate_tokens = opts
            .get("rotateTokens")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let rotate_ts = opts
            .get("rotateTailscale")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let custom_hostname = opts
            .get("customHostname")
            .and_then(Value::as_str)
            .unwrap_or("");
        let custom_path = opts
            .get("customPath")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut rotated_tokens = Vec::new();
        if rotate_tokens {
            let ids: Vec<String> = opts
                .get("instanceIds")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .filter(|v: &Vec<String>| !v.is_empty())
                .unwrap_or_else(|| self.inner.state.lock().unwrap().instance_order.clone());
            for id in ids {
                if let Ok(updated) = self.regenerate_auth_token(&id) {
                    rotated_tokens.push(json!({
                        "id": updated["id"],
                        "name": updated["name"],
                        "mcpUrl": updated["mcpUrl"]
                    }));
                }
            }
        }
        let tailscale = if rotate_ts {
            if !custom_hostname.trim().is_empty() {
                self.rotate_tailscale_hostname(custom_hostname).await
            } else {
                self.rotate_tailscale_path(None, custom_path).await
            }
        } else {
            Value::Null
        };
        let ts_ok = tailscale.is_null()
            || tailscale.get("ok").and_then(Value::as_bool) == Some(true);
        let _ = self.update_settings(json!({ "lastRotationReminderAt": unix_ms() }), false);
        json!({
            "ok": ts_ok,
            "rotatedTokens": rotated_tokens,
            "tailscale": tailscale,
            "instances": self.list_instances()
        })
    }

    pub fn create_conversation(&self, id: &str, title: &str, folder: &str) -> Result<Value, String> {
        let (conv, ser) = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return Err("Instance not found".to_string());
            };
            let existing: HashSet<String> = inst.conversations.keys().cloned().collect();
            let conv_id = generate_conversation_id(&existing);
            let clean_title = if title.trim().is_empty() {
                format!("Conversation {}", inst.conversations.len() + 1)
            } else {
                title.trim().to_string()
            };
            let target_folder = if folder.trim().is_empty() {
                inst.config.project_dir.clone()
            } else if folder.trim().eq_ignore_ascii_case("all") {
                "all".to_string()
            } else {
                resolve_path_string(folder.trim())
            };
            let now = unix_ms();
            let conv = json!({
                "id": conv_id,
                "title": clean_title,
                "folder": target_folder,
                "createdAt": now,
                "updatedAt": now,
                "steps": [],
                "plan": [],
                "latestCheckpointId": "",
                "latestShortId": conv_id,
                "legacyIds": [],
                "summaryPreview": ""
            });
            inst.conversations.insert(conv_id, conv.clone());
            save_conversations_for_instance(&self.inner.latch_home, inst);
            inst.send_control(json!({
                "type": "hydrate-conversations",
                "conversations": [conv]
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            (conv, ser)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        Ok(conv)
    }

    pub fn rename_conversation(&self, id: &str, conversation_id: &str, title: &str) -> bool {
        let clean = title.trim();
        if clean.is_empty() {
            return false;
        }
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            let Some(conv) = inst.conversations.get_mut(conversation_id) else {
                return false;
            };
            if let Some(obj) = conv.as_object_mut() {
                obj.insert("title".to_string(), json!(clean));
                obj.insert("updatedAt".to_string(), json!(unix_ms()));
            }
            save_conversations_for_instance(&self.inner.latch_home, inst);
            inst.send_control(json!({
                "type": "rename-conversation",
                "conversationId": conversation_id,
                "title": clean
            }));
            serialize_instance(inst, &self.inner.context_store_dir, false)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn delete_conversation(&self, id: &str, conversation_id: &str) -> bool {
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            let Some(conv) = inst.conversations.remove(conversation_id) else {
                return false;
            };
            let folders: Vec<String> = inst.config.folders.clone();
            for folder in &folders {
                let _ = delete_checkpoint_file(&self.inner.context_store_dir, folder, conversation_id);
                if let Some(cp_id) = conv.get("latestCheckpointId").and_then(Value::as_str) {
                    if !cp_id.is_empty() {
                        let _ = delete_checkpoint_file(&self.inner.context_store_dir, folder, cp_id);
                    }
                }
            }
            delete_conversation_snapshots(&self.inner.latch_home, conversation_id);
            inst.send_control(json!({
                "type": "delete-conversation",
                "conversationId": conversation_id
            }));
            let before_pin = inst.config.pinned_conversation_ids.len();
            inst.config
                .pinned_conversation_ids
                .retain(|pid| pid != conversation_id);
            if inst.config.pinned_conversation_ids.len() != before_pin {
                inst.config.pinned_conversation_id = inst
                    .config
                    .pinned_conversation_ids
                    .first()
                    .cloned()
                    .unwrap_or_default();
                inst.send_control(json!({
                    "type": "set-pinned-conversations",
                    "conversationIds": inst.config.pinned_conversation_ids
                }));
            }
            save_conversations_for_instance(&self.inner.latch_home, inst);
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn pin_conversation(&self, id: &str, conversation_id: &str, pinned: bool) -> Option<Vec<String>> {
        let (pins, ser) = {
            let mut st = self.inner.state.lock().unwrap();
            let inst = st.instances.get_mut(id)?;
            let clean = conversation_id.trim();
            if clean.is_empty() {
                inst.config.pinned_conversation_ids.clear();
            } else if !pinned {
                inst.config
                    .pinned_conversation_ids
                    .retain(|pid| pid != clean);
            } else if inst.conversations.contains_key(clean)
                && !inst
                    .config
                    .pinned_conversation_ids
                    .iter()
                    .any(|pid| pid == clean)
            {
                inst.config.pinned_conversation_ids.insert(0, clean.to_string());
            }
            let valid_convs: HashSet<String> = inst.conversations.keys().cloned().collect();
            inst.config
                .pinned_conversation_ids
                .retain(|pid| valid_convs.contains(pid));
            inst.config.pinned_conversation_id = inst
                .config
                .pinned_conversation_ids
                .first()
                .cloned()
                .unwrap_or_default();
            let pins = inst.config.pinned_conversation_ids.clone();
            inst.send_control(json!({
                "type": "set-pinned-conversations",
                "conversationIds": pins
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            (pins, ser)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        Some(pins)
    }

    pub fn archive_conversation(&self, id: &str, conversation_id: &str) -> Option<Value> {
        let (rec, ser, archived_list) = {
            let mut st = self.inner.state.lock().unwrap();
            let inst = st.instances.get_mut(id)?;
            let conv = inst.conversations.remove(conversation_id)?;
            let folder = conv
                .get("folder")
                .and_then(Value::as_str)
                .filter(|f| !f.eq_ignore_ascii_case("all"))
                .unwrap_or(&inst.config.project_dir)
                .to_string();
            let mut bundled_cps = Vec::new();
            if let Some(detail) = get_checkpoint_detail(&self.inner.context_store_dir, &folder, conversation_id) {
                bundled_cps.push(detail);
            }
            let _ = delete_checkpoint_file(&self.inner.context_store_dir, &folder, conversation_id);
            let mut slim_snapshots = Vec::new();
            if let Some(steps) = conv.get("steps").and_then(Value::as_array) {
                for step in steps {
                    if let Some(step_id) = step.get("id").and_then(Value::as_str) {
                        if let Some(snap) =
                            load_step_snapshot(&self.inner.latch_home, conversation_id, step_id)
                        {
                            slim_snapshots.push(slim_step_snapshot(&snap, step_id));
                        }
                    }
                }
            }
            let rec = json!({
                "archiveId": generate_uuid_v4(),
                "archivedAt": unix_ms(),
                "sourceInstanceId": inst.config.id,
                "sourceInstanceName": inst.config.name,
                "folder": folder,
                "conversation": conv,
                "checkpoints": bundled_cps,
                "stepSnapshots": slim_snapshots
            });
            inst.send_control(json!({
                "type": "delete-conversation",
                "conversationId": conversation_id
            }));
            inst.config
                .pinned_conversation_ids
                .retain(|pid| pid != conversation_id);
            inst.config.pinned_conversation_id = inst
                .config
                .pinned_conversation_ids
                .first()
                .cloned()
                .unwrap_or_default();
            save_conversations_for_instance(&self.inner.latch_home, inst);
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            if !collect_active_conversation_ids(&st.instances, None).contains(conversation_id) {
                delete_conversation_snapshots(&self.inner.latch_home, conversation_id);
            }
            st.archived.insert(0, rec.clone());
            save_archived_to_disk(&self.inner.latch_home, &st.archived);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            let archived_list = list_archived_summaries(&st.archived);
            (rec, ser, archived_list)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        self.emit(CoreEvent::ArchiveUpdated(archived_list));
        Some(rec)
    }

    pub fn list_archived_conversations(&self) -> Vec<Value> {
        let st = self.inner.state.lock().unwrap();
        list_archived_summaries(&st.archived)
    }

    pub fn restore_archived_conversation(
        &self,
        archive_id: &str,
        target_instance_id: &str,
        add_folder: bool,
    ) -> Result<Value, String> {
        let (conv_out, ser, archived_list) = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(idx) = st
                .archived
                .iter()
                .position(|a| a.get("archiveId").and_then(Value::as_str) == Some(archive_id))
            else {
                return Err("Archived conversation not found.".to_string());
            };
            if !st.instances.contains_key(target_instance_id) {
                return Err("Target instance not found.".to_string());
            }
            let arch = st.archived.remove(idx);
            let conv = arch
                .get("conversation")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let cid = conv
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let folder = arch
                .get("folder")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();

            if let Some(cps) = arch.get("checkpoints").and_then(Value::as_array) {
                for cp in cps {
                    let cp_id = cp.get("id").and_then(Value::as_str).unwrap_or(&cid);
                    let title = cp.get("title").and_then(Value::as_str).unwrap_or("");
                    let content = cp.get("content").and_then(Value::as_str).unwrap_or("");
                    if !folder.is_empty() && !content.is_empty() {
                        let _ = save_checkpoint_content(
                            &self.inner.context_store_dir,
                            &folder,
                            cp_id,
                            &cid,
                            title,
                            content,
                        );
                    }
                }
            }

            if let Some(snaps) = arch.get("stepSnapshots").and_then(Value::as_array) {
                if !cid.is_empty() {
                    for snap in snaps {
                        if let Some(step_id) = snap.get("stepId").and_then(Value::as_str) {
                            let _ = save_slim_step_snapshot(
                                &self.inner.latch_home,
                                &cid,
                                step_id,
                                snap,
                            );
                        }
                    }
                }
            }

            let inst = st.instances.get_mut(target_instance_id).unwrap();
            if add_folder
                && !folder.is_empty()
                && Path::new(&folder).exists()
                && !inst
                    .config
                    .folders
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&folder))
            {
                inst.config.folders.push(folder.clone());
            }
            if !cid.is_empty() {
                inst.conversations.insert(cid, conv.clone());
                inst.send_control(json!({
                    "type": "hydrate-conversations",
                    "conversations": [conv]
                }));
                save_conversations_for_instance(&self.inner.latch_home, inst);
            }
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_archived_to_disk(&self.inner.latch_home, &st.archived);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            let archived_list = list_archived_summaries(&st.archived);
            (conv, ser, archived_list)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        self.emit(CoreEvent::ArchiveUpdated(archived_list));
        Ok(conv_out)
    }

    pub fn delete_archived_conversation(&self, archive_id: &str) -> bool {
        let (removed, archived_list) = {
            let mut st = self.inner.state.lock().unwrap();
            let before = st.archived.len();
            st.archived
                .retain(|a| a.get("archiveId").and_then(Value::as_str) != Some(archive_id));
            let removed = st.archived.len() != before;
            if removed {
                save_archived_to_disk(&self.inner.latch_home, &st.archived);
            }
            (removed, list_archived_summaries(&st.archived))
        };
        if removed {
            self.emit(CoreEvent::ArchiveUpdated(archived_list));
        }
        removed
    }

    pub fn get_checkpoint_detail(&self, folder_path: &str, checkpoint_id: &str) -> Option<Value> {
        get_checkpoint_detail(&self.inner.context_store_dir, folder_path, checkpoint_id)
    }

    pub fn save_conversation_context(&self, payload: &Value) -> Result<Value, String> {
        let inst_id = payload.get("id").and_then(Value::as_str).unwrap_or("");
        let conv_id = payload
            .get("conversationId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let checkpoint_id = payload
            .get("checkpointId")
            .and_then(Value::as_str)
            .unwrap_or(conv_id);
        let title = payload.get("title").and_then(Value::as_str).unwrap_or("");
        let content = payload.get("content").and_then(Value::as_str).unwrap_or("");
        let req_folder = payload
            .get("folderPath")
            .and_then(Value::as_str)
            .unwrap_or("");

        let storage_folder = if !req_folder.is_empty() && !req_folder.eq_ignore_ascii_case("all") {
            req_folder.to_string()
        } else {
            let st = self.inner.state.lock().unwrap();
            st.instances
                .get(inst_id)
                .map(|i| i.config.project_dir.clone())
                .unwrap_or_default()
        };
        if storage_folder.is_empty() {
            return Err("Workspace folder is required to save conversation context.".to_string());
        }
        let target_id = if !checkpoint_id.trim().is_empty() {
            checkpoint_id
        } else if !conv_id.trim().is_empty() {
            conv_id
        } else {
            return Err("Conversation or checkpoint ID is required.".to_string());
        };
        let detail = save_checkpoint_content(
            &self.inner.context_store_dir,
            &storage_folder,
            target_id,
            conv_id,
            title,
            content,
        )?;
        if !inst_id.is_empty() {
            if let Some(ser) = self.get_instance(inst_id) {
                self.emit(CoreEvent::InstanceUpdated(ser));
            }
        }
        Ok(detail)
    }

    pub fn delete_checkpoint(&self, id: &str, folder_path: &str, checkpoint_id: &str) -> bool {
        let ok = delete_checkpoint_file(&self.inner.context_store_dir, folder_path, checkpoint_id);
        if ok && !id.is_empty() {
            if let Some(ser) = self.get_instance(id) {
                self.emit(CoreEvent::InstanceUpdated(ser));
            }
        }
        ok
    }

    pub fn reset_context_meter(&self, id: &str, conversation_id: &str) -> bool {
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let s = st.settings.clone();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            let zero = json!({
                "tokens": 0,
                "calls": 0,
                "budget": s.context_budget_tokens,
                "warnRatio": (s.context_warn_pct as f64) / 100.0,
                "urgentRatio": (s.context_urgent_pct as f64) / 100.0,
                "ratio": 0.0,
                "lastCallAt": 0
            });
            if !conversation_id.is_empty() && inst.conversations.contains_key(conversation_id) {
                if let Some(conv) = inst.conversations.get_mut(conversation_id) {
                    if let Some(obj) = conv.as_object_mut() {
                        obj.insert("contextUsage".to_string(), zero.clone());
                    }
                }
                inst.send_control(json!({
                    "type": "reset-context-meter",
                    "conversationId": conversation_id
                }));
            } else {
                inst.context_usage = zero.clone();
                for conv in inst.conversations.values_mut() {
                    if let Some(obj) = conv.as_object_mut() {
                        obj.insert("contextUsage".to_string(), zero.clone());
                    }
                }
                inst.send_control(json!({
                    "type": "reset-context-meter",
                    "conversationId": "*"
                }));
            }
            save_conversations_for_instance(&self.inner.latch_home, inst);
            serialize_instance(inst, &self.inner.context_store_dir, false)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn get_step_diff(&self, conversation_id: &str, step_id: &str, inst_id: &str) -> Value {
        if let Some(snap) = load_step_snapshot(&self.inner.latch_home, conversation_id, step_id) {
            if snap
                .get("diff")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false)
            {
                return snap;
            }
        }
        // Fallback to in-memory step diff loaded from gui-conversations/<id>.json
        if let Ok(st) = self.inner.state.lock() {
            let candidates: Vec<&InstanceRuntime> = if !inst_id.is_empty() {
                st.instances.get(inst_id).into_iter().collect()
            } else {
                st.instances.values().collect()
            };
            for inst in candidates {
                if let Some(conv) = inst.conversations.get(conversation_id) {
                    if let Some(steps) = conv.get("steps").and_then(Value::as_array) {
                        if let Some(step) = steps
                            .iter()
                            .find(|s| s.get("id").and_then(Value::as_str) == Some(step_id))
                        {
                            if let Some(diff) = step.get("diff").and_then(Value::as_str) {
                                return json!({
                                    "stepId": step_id,
                                    "relPath": step.get("path").and_then(Value::as_str).unwrap_or(""),
                                    "op": step.get("op").and_then(Value::as_str).unwrap_or("modify"),
                                    "diff": diff,
                                });
                            }
                        }
                    }
                }
            }
        }
        load_step_snapshot(&self.inner.latch_home, conversation_id, step_id)
            .unwrap_or_else(|| json!({ "stepId": step_id, "diff": "" }))
    }

    pub fn get_workspace_intel(&self, folder_arg: &Value) -> Value {
        let folders: Vec<String> = match folder_arg {
            Value::String(s) if !s.trim().is_empty() => vec![s.clone()],
            Value::Array(arr) => arr
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .collect(),
            _ => Vec::new(),
        };
        let primary = folders.first().cloned().unwrap_or_default();
        let folder_scope = if folders.len() > 1 {
            "all".to_string()
        } else {
            primary.clone()
        };
        if !folders.is_empty() {
            let _ = refresh_folder_git_cache(&folders, false);
        }
        let git = if !primary.is_empty() {
            get_cached_folder_git(&primary)
        } else {
            json!({ "isRepo": false, "branch": "", "dirtyCount": 0 })
        };
        let extra_dirs = self.get_settings_struct().extra_skill_dirs;
        let rules = discover_project_rules(&folders);
        let skills = discover_skills(&folders, &extra_dirs);
        json!({
            "folder": folder_scope,
            "folders": folders,
            "git": git,
            "rules": rules,
            "skills": skills,
            "projectDir": primary
        })
    }

    pub fn save_rule_file(
        &self,
        folder_path: &str,
        file_name: &str,
        content: &str,
    ) -> Result<Value, String> {
        save_project_rule_file(folder_path, file_name, content)
    }

    pub fn read_skill_detail(&self, folder_path: &Value, skill_id: &str) -> Option<Value> {
        let folders: Vec<String> = match folder_path {
            Value::String(s) if !s.trim().is_empty() => vec![s.clone()],
            Value::Array(arr) => arr
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect(),
            _ => Vec::new(),
        };
        let extra_dirs = self.get_settings_struct().extra_skill_dirs;
        read_skill_detail(&folders, &extra_dirs, skill_id)
    }

    pub fn save_instance_instruction(&self, id: &str, item: &Value) -> Result<Value, String> {
        let (saved_item, ser) = {
            let mut st = self.inner.state.lock().unwrap();
            let app_instr = st.settings.app_system_instructions.clone();
            let Some(inst) = st.instances.get_mut(id) else {
                return Err("Instance not found".to_string());
            };
            let item_id = item
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .unwrap_or_else(generate_uuid_v4);
            let title: String = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Custom Instruction")
                .chars()
                .take(120)
                .collect();
            let raw_target = item
                .get("targetFolder")
                .and_then(Value::as_str)
                .unwrap_or("all");
            let target = if raw_target.eq_ignore_ascii_case("all") || raw_target.trim().is_empty() {
                "all".to_string()
            } else {
                resolve_path_string(raw_target)
            };
            let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let content: String = item
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(16000)
                .collect();
            let next = json!({
                "id": item_id,
                "title": title,
                "targetFolder": target,
                "enabled": enabled,
                "content": content,
                "updatedAt": unix_ms()
            });
            if let Some(existing) = inst
                .config
                .custom_instructions
                .iter_mut()
                .find(|x| x.get("id").and_then(Value::as_str) == Some(item_id.as_str()))
            {
                *existing = next.clone();
            } else {
                inst.config.custom_instructions.push(next.clone());
            }
            inst.send_control(json!({
                "type": "update-instructions",
                "appInstructions": app_instr,
                "instanceInstructions": inst.config.custom_instructions
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            (next, ser)
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        Ok(saved_item)
    }

    pub fn toggle_instance_instruction(&self, id: &str, instruction_id: &str, enabled: bool) -> bool {
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let app_instr = st.settings.app_system_instructions.clone();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            let mut found = false;
            for item in &mut inst.config.custom_instructions {
                if item.get("id").and_then(Value::as_str) == Some(instruction_id) {
                    if let Some(obj) = item.as_object_mut() {
                        obj.insert("enabled".to_string(), json!(enabled));
                        obj.insert("updatedAt".to_string(), json!(unix_ms()));
                    }
                    found = true;
                }
            }
            if !found {
                return false;
            }
            inst.send_control(json!({
                "type": "update-instructions",
                "appInstructions": app_instr,
                "instanceInstructions": inst.config.custom_instructions
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn delete_instance_instruction(&self, id: &str, instruction_id: &str) -> bool {
        let ser = {
            let mut st = self.inner.state.lock().unwrap();
            let app_instr = st.settings.app_system_instructions.clone();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            let before = inst.config.custom_instructions.len();
            inst.config
                .custom_instructions
                .retain(|x| x.get("id").and_then(Value::as_str) != Some(instruction_id));
            if inst.config.custom_instructions.len() == before {
                return false;
            }
            inst.send_control(json!({
                "type": "update-instructions",
                "appInstructions": app_instr,
                "instanceInstructions": inst.config.custom_instructions
            }));
            let ser = serialize_instance(inst, &self.inner.context_store_dir, false);
            save_instances_to_disk(&self.inner.latch_home, &st.instances, &st.instance_order);
            ser
        };
        self.emit(CoreEvent::InstanceUpdated(ser));
        true
    }

    pub fn bulk_set_intel_enabled(&self, id: &str, payload: &Value) -> Value {
        let enabled = payload
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let mut updated = 0usize;
        if let Some(ids) = payload.get("instructionIds").and_then(Value::as_array) {
            for item in ids {
                if let Some(iid) = item.as_str() {
                    if self.toggle_instance_instruction(id, iid, enabled) {
                        updated += 1;
                    }
                }
            }
        }
        let mut settings = self.get_settings_struct();
        let mut settings_changed = false;
        if let Some(rule_paths) = payload.get("rulePaths").and_then(Value::as_array) {
            for r in rule_paths.iter().filter_map(Value::as_str) {
                let norm = resolve_path_string(r).to_lowercase();
                if enabled {
                    let before = settings.disabled_rules.len();
                    settings.disabled_rules.retain(|x| !x.eq_ignore_ascii_case(&norm));
                    if settings.disabled_rules.len() != before {
                        settings_changed = true;
                        updated += 1;
                    }
                } else if !settings
                    .disabled_rules
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(&norm))
                {
                    settings.disabled_rules.push(norm);
                    settings_changed = true;
                    updated += 1;
                }
            }
        }
        if let Some(skill_ids) = payload.get("skillIds").and_then(Value::as_array) {
            for s in skill_ids.iter().filter_map(Value::as_str) {
                let key = s.trim().to_lowercase();
                if enabled {
                    let before = settings.disabled_skills.len();
                    settings.disabled_skills.retain(|x| !x.eq_ignore_ascii_case(&key));
                    if settings.disabled_skills.len() != before {
                        settings_changed = true;
                        updated += 1;
                    }
                } else if !settings
                    .disabled_skills
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(&key))
                {
                    settings.disabled_skills.push(key);
                    settings_changed = true;
                    updated += 1;
                }
            }
        }
        let out_settings = if settings_changed {
            self.update_settings(
                json!({
                    "disabledRules": settings.disabled_rules,
                    "disabledSkills": settings.disabled_skills
                }),
                false,
            )
            .0
        } else {
            self.get_settings_json()
        };
        json!({ "updated": updated, "settings": out_settings })
    }

    pub fn bulk_delete_instructions(&self, id: &str, ids: &[String]) -> Value {
        let mut deleted = 0usize;
        for iid in ids {
            if self.delete_instance_instruction(id, iid) {
                deleted += 1;
            }
        }
        json!({ "deleted": deleted })
    }

    pub fn close_browser(&self, id: &str) -> bool {
        let st = self.inner.state.lock().unwrap();
        let Some(inst) = st.instances.get(id) else {
            return false;
        };
        inst.send_control(json!({ "type": "close-browser" }))
    }

    pub fn stop_command(&self, id: &str, cmd_id: &str) -> bool {
        let (sent, ser) = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return false;
            };
            let sent = inst.send_control(json!({ "type": "job-stop", "id": cmd_id }));
            let mut ser = None;
            if !sent {
                if let Some(cmd) = inst.commands.get_mut(cmd_id) {
                    if cmd.get("status").and_then(Value::as_str) == Some("running") {
                        if let Some(obj) = cmd.as_object_mut() {
                            obj.insert("status".to_string(), json!("stopped"));
                            obj.insert("endTime".to_string(), json!(unix_ms()));
                        }
                        ser = Some(serialize_instance(inst, &self.inner.context_store_dir, false));
                    }
                }
            }
            (sent || inst.commands.contains_key(cmd_id), ser)
        };
        if let Some(s) = ser {
            self.emit(CoreEvent::InstanceUpdated(s));
        }
        sent
    }

    pub fn clear_exited_commands(&self, id: &str, folder_filter: &str) -> usize {
        let (removed_ids, ser) = {
            let mut st = self.inner.state.lock().unwrap();
            let Some(inst) = st.instances.get_mut(id) else {
                return 0;
            };
            let filter_trimmed = folder_filter.trim();
            let filter_all = filter_trimmed.is_empty() || filter_trimmed.eq_ignore_ascii_case("all");
            let to_remove: Vec<String> = inst
                .commands
                .iter()
                .filter(|(_, cmd)| {
                    if cmd.get("status").and_then(Value::as_str) == Some("running") {
                        return false;
                    }
                    if filter_all {
                        return true;
                    }
                    command_matches_folder_filter(inst, cmd, filter_trimmed)
                })
                .map(|(cid, _)| cid.clone())
                .collect();
            for cid in &to_remove {
                inst.commands.remove(cid);
            }
            if !to_remove.is_empty() {
                if inst.cleared_command_ids.len() + to_remove.len() > 512 {
                    inst.cleared_command_ids.clear();
                }
                for cid in &to_remove {
                    inst.cleared_command_ids.insert(cid.clone());
                }
                inst.send_control(json!({
                    "type": "clear-jobs",
                    "ids": to_remove,
                }));
            }
            let ser = if !to_remove.is_empty() {
                Some(serialize_instance(inst, &self.inner.context_store_dir, false))
            } else {
                None
            };
            (to_remove, ser)
        };
        if let Some(s) = ser {
            self.emit(CoreEvent::InstanceUpdated(s));
        }
        removed_ids.len()
    }

    pub fn get_command_output(&self, id: &str, cmd_id: &str) -> Option<Value> {
        let st = self.inner.state.lock().unwrap();
        let inst = st.instances.get(id)?;
        let cmd = inst.commands.get(cmd_id)?.clone();
        let full_len = cmd
            .get("output")
            .and_then(Value::as_str)
            .map(str::len)
            .unwrap_or(0);
        let mut out = cmd;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("outputLength".to_string(), json!(full_len));
            obj.insert("outputTruncated".to_string(), json!(false));
        }
        Some(out)
    }

    fn push_log(&self, id: &str, source: &str, level: &str, message: &str) {
        let entry = {
            let mut st = self.inner.state.lock().unwrap();
            let max_logs = st.settings.max_log_lines as usize;
            let Some(inst) = st.instances.get_mut(id) else {
                return;
            };
            push_log_entry(inst, source, level, message, max_logs)
        };
        if let Some(e) = entry {
            self.emit(CoreEvent::InstanceLog {
                instance_id: id.to_string(),
                entry: e,
            });
        }
    }

    fn emit(&self, evt: CoreEvent) {
        if let Some(sink) = &self.inner.event_sink {
            sink(evt);
        }
    }
}

fn value_to_id_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn push_log_entry(
    inst: &mut InstanceRuntime,
    source: &str,
    level: &str,
    message: &str,
    max_logs: usize,
) -> Option<Value> {
    let trimmed = message.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    let seq = NEXT_LOG_SEQ.fetch_add(1, Ordering::Relaxed);
    let now = unix_ms();
    let entry = json!({
        "id": format!("{now}-{seq}"),
        "ts": now,
        "source": source,
        "level": level,
        "message": trimmed
    });
    inst.logs.push(entry.clone());
    let cap = max_logs.max(50);
    if inst.logs.len() > cap {
        let excess = inst.logs.len() - cap;
        inst.logs.drain(0..excess);
    }
    Some(entry)
}

fn collect_active_conversation_ids(
    instances: &HashMap<String, InstanceRuntime>,
    exclude_inst_id: Option<&str>,
) -> HashSet<String> {
    let mut ids = HashSet::new();
    for (inst_id, inst) in instances {
        if exclude_inst_id == Some(inst_id.as_str()) {
            continue;
        }
        for conv_id in inst.conversations.keys() {
            ids.insert(conv_id.clone());
        }
    }
    ids
}

fn slim_step_snapshot(snap: &Value, fallback_step_id: &str) -> Value {
    let mut out = snap.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.remove("beforeContent");
        obj.remove("afterContent");
        if obj
            .get("stepId")
            .and_then(Value::as_str)
            .map(str::is_empty)
            .unwrap_or(true)
        {
            obj.insert("stepId".to_string(), json!(fallback_step_id));
        }
    }
    out
}

fn prune_exited_commands(inst: &mut InstanceRuntime) {
    let mut exited: Vec<(String, u64)> = inst
        .commands
        .iter()
        .filter(|(_, cmd)| cmd.get("status").and_then(Value::as_str) != Some("running"))
        .map(|(id, cmd)| {
            let ts = cmd
                .get("endTime")
                .and_then(Value::as_u64)
                .or_else(|| cmd.get("startTime").and_then(Value::as_u64))
                .unwrap_or(0);
            (id.clone(), ts)
        })
        .collect();
    if exited.len() <= MAX_EXITED_COMMANDS {
        return;
    }
    exited.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    let to_drop = exited.len() - MAX_EXITED_COMMANDS;
    for (id, _) in exited.into_iter().take(to_drop) {
        inst.commands.remove(&id);
    }
}

fn mark_running_commands_exited(inst: &mut InstanceRuntime, status: &str) {
    let now = unix_ms();
    for cmd in inst.commands.values_mut() {
        if cmd.get("status").and_then(Value::as_str) == Some("running") {
            if let Some(obj) = cmd.as_object_mut() {
                obj.insert("status".to_string(), json!(status));
                if obj.get("endTime").map(Value::is_null).unwrap_or(true) {
                    obj.insert("endTime".to_string(), json!(now));
                }
            }
        }
    }
}

fn normalize_folder_key(p: &str) -> String {
    let trimmed = p.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    resolve_path_string(trimmed)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

fn command_matches_folder_filter(
    inst: &InstanceRuntime,
    cmd: &Value,
    folder_filter: &str,
) -> bool {
    let trimmed = folder_filter.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
        return true;
    }
    let target = normalize_folder_key(trimmed);
    if target.is_empty() {
        return true;
    }
    let folders: Vec<&str> = if !inst.config.folders.is_empty() {
        inst.config.folders.iter().map(String::as_str).collect()
    } else if !inst.config.project_dir.is_empty() {
        vec![inst.config.project_dir.as_str()]
    } else {
        Vec::new()
    };
    let cwd = cmd.get("cwd").and_then(Value::as_str).unwrap_or("");
    let norm_cwd = normalize_folder_key(cwd);
    if !norm_cwd.is_empty() && (norm_cwd == target || norm_cwd.starts_with(&format!("{target}/"))) {
        return true;
    }
    let mut best = "";
    let mut best_len = 0usize;
    if !norm_cwd.is_empty() {
        for f in &folders {
            let nf = normalize_folder_key(f);
            if nf.is_empty() {
                continue;
            }
            if (norm_cwd == nf || norm_cwd.starts_with(&format!("{nf}/"))) && nf.len() > best_len {
                best = f;
                best_len = nf.len();
            }
        }
    }
    let owner = if !best.is_empty() {
        best
    } else if let Some(f) = cmd
        .get("folder")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        f
    } else if !inst.config.project_dir.is_empty() {
        inst.config.project_dir.as_str()
    } else {
        folders.first().copied().unwrap_or("")
    };
    !owner.is_empty() && normalize_folder_key(owner) == target
}

fn apply_snapshot(inst: &mut InstanceRuntime, msg: &Value) {
    if let Some(files) = msg.get("files").and_then(Value::as_array) {
        inst.change_log.clear();
        for f in files {
            if let Some(p) = f.get("path").and_then(Value::as_str) {
                inst.change_log.insert(p.to_string(), f.clone());
            }
        }
    }
    if let Some(commands) = msg.get("commands").and_then(Value::as_array) {
        let now = unix_ms();
        let mut by_id: HashMap<String, &Value> = HashMap::new();
        for c in commands {
            let cid = value_to_id_string(c.get("id").unwrap_or(&Value::Null));
            if !cid.is_empty() {
                by_id.insert(cid, c);
            }
        }
        for (cid, cmd) in inst.commands.iter_mut() {
            if cmd.get("status").and_then(Value::as_str) != Some("running") {
                continue;
            }
            match by_id.get(cid) {
                None => {
                    if let Some(obj) = cmd.as_object_mut() {
                        obj.insert("status".to_string(), json!("exited"));
                        obj.insert("endTime".to_string(), json!(now));
                    }
                }
                Some(snap) => {
                    let s_status = snap.get("status").and_then(Value::as_str).unwrap_or("exited");
                    if s_status != "running" {
                        if let Some(obj) = cmd.as_object_mut() {
                            obj.insert("status".to_string(), json!(s_status));
                            if let Some(code) = snap.get("code") {
                                obj.insert("code".to_string(), code.clone());
                            }
                            obj.insert(
                                "endTime".to_string(),
                                snap.get("endTime").cloned().unwrap_or_else(|| json!(now)),
                            );
                        }
                    }
                }
            }
        }
        for (cid, snap) in by_id {
            if inst.commands.contains_key(&cid) || inst.cleared_command_ids.contains(&cid) {
                continue;
            }
            let output = snap
                .get("lines")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            inst.commands.insert(
                cid.clone(),
                json!({
                    "id": cid,
                    "command": snap.get("command").and_then(Value::as_str).unwrap_or(""),
                    "cwd": snap.get("cwd").and_then(Value::as_str).unwrap_or(&inst.config.project_dir),
                    "pid": snap.get("pid").cloned().unwrap_or(Value::Null),
                    "background": snap.get("background").and_then(Value::as_bool).unwrap_or(false),
                    "status": snap.get("status").and_then(Value::as_str).unwrap_or("exited"),
                    "startTime": snap.get("startTime").and_then(Value::as_u64).unwrap_or(now),
                    "endTime": snap.get("endTime").cloned().unwrap_or(Value::Null),
                    "code": snap.get("code").cloned().unwrap_or(Value::Null),
                    "output": output
                }),
            );
        }
        prune_exited_commands(inst);
    }
}

fn create_runtime_state(mut cfg: InstanceConfig, settings: &AppSettings) -> InstanceRuntime {
    let primary = resolve_path_string(&cfg.project_dir);
    cfg.project_dir = primary.clone();
    if cfg.folders.is_empty() && !primary.is_empty() {
        cfg.folders.push(primary.clone());
    }
    if cfg.auth_token.is_empty() {
        cfg.auth_token = generate_auth_token();
    }
    if cfg.created_at == 0 {
        cfg.created_at = unix_ms();
    }
    if cfg.token_rotated_at == 0 {
        cfg.token_rotated_at = cfg.created_at;
    }
    if cfg.pinned_conversation_ids.is_empty() && !cfg.pinned_conversation_id.trim().is_empty() {
        cfg.pinned_conversation_ids
            .push(cfg.pinned_conversation_id.trim().to_string());
    }
    if !matches!(
        cfg.approval_mode.as_str(),
        "default" | "auto" | "review" | "turbo"
    ) {
        cfg.approval_mode = "default".to_string();
    }

    InstanceRuntime {
        config: cfg,
        server_status: "stopped".to_string(),
        tunnel_status: "stopped".to_string(),
        public_url: String::new(),
        error_message: String::new(),
        tunnel_action_url: String::new(),
        live_activity: None,
        logs: Vec::new(),
        change_log: HashMap::new(),
        history: Vec::new(),
        conversations: HashMap::new(),
        context_usage: json!({
            "tokens": 0,
            "budget": settings.context_budget_tokens,
            "warnRatio": (settings.context_warn_pct as f64) / 100.0,
            "urgentRatio": (settings.context_urgent_pct as f64) / 100.0,
            "ratio": 0.0,
            "calls": 0,
            "sinceCheckpoint": Value::Null
        }),
        commands: HashMap::new(),
        cleared_command_ids: HashSet::new(),
        approvals: Vec::new(),
        server_restarts: 0,
        server_started_at: 0,
        proc_gen: 0,
        running: None,
        tunnel: None,
        previous_public_url_on_boot: String::new(),
        checked_link_regen_on_boot: false,
    }
}

fn serialize_instance(
    inst: &InstanceRuntime,
    context_store_dir: &Path,
    include_full_cmd_output: bool,
) -> Value {
    let c = &inst.config;
    let active_url = if !inst.public_url.is_empty() {
        inst.public_url.as_str()
    } else {
        c.last_public_url.as_str()
    };
    let mcp_url = if !active_url.is_empty() {
        format!("{active_url}/mcp?token={}", c.auth_token)
    } else {
        String::new()
    };
    let local_mcp_url = format!("http://127.0.0.1:{}/mcp?token={}", c.port, c.auth_token);

    let mut checkpoints: Vec<Value> = Vec::new();
    for f in &c.folders {
        checkpoints.extend(collect_checkpoints_for_folder(context_store_dir, f));
    }
    let mut cp_by_conv: HashMap<String, Vec<Value>> = HashMap::new();
    for cp in &checkpoints {
        if let Some(cid) = cp
            .get("conversationId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            cp_by_conv.entry(cid.to_string()).or_default().push(cp.clone());
        }
    }

    let pinned_ids: Vec<String> = c
        .pinned_conversation_ids
        .iter()
        .filter(|pid| inst.conversations.contains_key(*pid))
        .cloned()
        .collect();
    let pinned_set: HashSet<&str> = pinned_ids.iter().map(String::as_str).collect();

    let mut conv_list: Vec<Value> = inst
        .conversations
        .values()
        .map(|conv| {
            let cid = conv.get("id").and_then(Value::as_str).unwrap_or("");
            let linked = cp_by_conv.get(cid).cloned().unwrap_or_default();
            let latest = linked.first();
            let mut out = conv.clone();
            if let Some(obj) = out.as_object_mut() {
                // Strip heavy inline diff/content blobs from steps; UI fetches them on demand via latch:get-step-diff.
                if let Some(steps) = obj.get_mut("steps").and_then(Value::as_array_mut) {
                    for step in steps.iter_mut() {
                        if let Some(so) = step.as_object_mut() {
                            so.remove("diff");
                            so.remove("beforeContent");
                            so.remove("afterContent");
                        }
                    }
                }
                if let Some(l) = latest {
                    if let Some(lid) = l.get("id").and_then(Value::as_str) {
                        obj.insert("latestCheckpointId".to_string(), json!(lid));
                    }
                    if let Some(lsid) = l.get("shortId").and_then(Value::as_str) {
                        obj.insert("latestShortId".to_string(), json!(lsid));
                    }
                }
                obj.insert("checkpointCount".to_string(), json!(linked.len()));
                obj.insert("checkpoints".to_string(), Value::Array(linked));
            }
            out
        })
        .collect();

    conv_list.sort_by(|a, b| {
        let a_pin = pinned_set.contains(a.get("id").and_then(Value::as_str).unwrap_or(""));
        let b_pin = pinned_set.contains(b.get("id").and_then(Value::as_str).unwrap_or(""));
        b_pin.cmp(&a_pin).then_with(|| {
            let tb = b
                .get("updatedAt")
                .or_else(|| b.get("createdAt"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let ta = a
                .get("updatedAt")
                .or_else(|| a.get("createdAt"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            tb.cmp(&ta)
        })
    });

    let commands_list: Vec<Value> = inst
        .commands
        .values()
        .map(|cmd| {
            let full = cmd.get("output").and_then(Value::as_str).unwrap_or("");
            let truncated = !include_full_cmd_output && full.len() > CMD_INLINE_OUTPUT_LIMIT;
            let sliced = if truncated {
                let start = full.len() - CMD_INLINE_OUTPUT_LIMIT;
                let safe = full
                    .char_indices()
                    .find(|(idx, _)| *idx >= start)
                    .map(|(idx, _)| idx)
                    .unwrap_or(0);
                &full[safe..]
            } else {
                full
            };
            let mut out = cmd.clone();
            if let Some(obj) = out.as_object_mut() {
                obj.insert("output".to_string(), json!(sliced));
                obj.insert("outputLength".to_string(), json!(full.len()));
                obj.insert("outputTruncated".to_string(), json!(truncated));
            }
            out
        })
        .collect();

    let live_files: Vec<Value> = inst.change_log.values().cloned().collect();

    json!({
        "id": c.id,
        "name": c.name,
        "projectDir": c.project_dir,
        "folders": c.folders,
        "disabledFolders": c.disabled_folders,
        "folderGit": Value::Object(get_cached_folder_git_map(&c.folders)),
        "port": c.port,
        "authToken": c.auth_token,
        "tokenRotatedAt": c.token_rotated_at,
        "approvalMode": c.approval_mode,
        "tunnelProvider": c.tunnel_provider,
        "tailscaleHttpsPort": c.tailscale_https_port,
        "tailscalePathPrefix": c.tailscale_path_prefix,
        "tunnelMode": c.tunnel_mode,
        "fixedPublicUrl": c.fixed_public_url,
        "lastPublicUrl": c.last_public_url,
        "pinnedConversationIds": pinned_ids,
        "pinnedConversationId": pinned_ids.first().cloned().unwrap_or_default(),
        "allowedCommands": c.allowed_commands,
        "customInstructions": c.custom_instructions,
        "autoStart": c.auto_start,
        "createdAt": c.created_at,
        "serverStatus": inst.server_status,
        "tunnelStatus": inst.tunnel_status,
        "publicUrl": inst.public_url,
        "mcpUrl": mcp_url,
        "localMcpUrl": local_mcp_url,
        "errorMessage": inst.error_message,
        "tunnelActionUrl": inst.tunnel_action_url,
        "liveActivity": inst.live_activity,
        "logs": inst.logs,
        "liveFiles": live_files,
        "history": inst.history,
        "conversations": conv_list,
        "checkpoints": checkpoints,
        "contextUsage": inst.context_usage,
        "commands": commands_list,
        "approvals": inst.approvals
    })
}

fn list_archived_summaries(archived: &[Value]) -> Vec<Value> {
    archived
        .iter()
        .map(|a| {
            let mut out = a.clone();
            if let Some(obj) = out.as_object_mut() {
                let snap_count = obj
                    .remove("stepSnapshots")
                    .and_then(|v| v.as_array().map(|arr| arr.len()))
                    .unwrap_or(0);
                let cp_count = obj
                    .get("checkpoints")
                    .and_then(Value::as_array)
                    .map(|arr| arr.len())
                    .unwrap_or(0);
                obj.insert("snapshotCount".to_string(), json!(snap_count));
                obj.insert("checkpointCount".to_string(), json!(cp_count));
            }
            out
        })
        .collect()
}

fn merge_json_tolerant<T>(raw_val: &Value, default_val: T) -> T
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    if let Ok(direct) = serde_json::from_value::<T>(raw_val.clone()) {
        return direct;
    }
    let Ok(Value::Object(mut base_map)) = serde_json::to_value(&default_val) else {
        return default_val;
    };
    let Some(src_obj) = raw_val.as_object() else {
        return default_val;
    };
    // Merge field-by-field so one malformed/null field never discards the rest of the config.
    for (k, v) in src_obj {
        if v.is_null() {
            continue;
        }
        let Some(existing) = base_map.get(k) else {
            continue;
        };
        let coerced = if existing.is_u64() {
            if let Some(u) = v.as_u64() {
                Value::from(u)
            } else if let Some(f) = v.as_f64().filter(|f| f.is_finite() && *f >= 0.0) {
                Value::from(f.round() as u64)
            } else if let Some(s) = v.as_str().and_then(|s| s.trim().parse::<u64>().ok()) {
                Value::from(s)
            } else {
                continue;
            }
        } else {
            v.clone()
        };
        let mut trial_map = base_map.clone();
        trial_map.insert(k.clone(), coerced.clone());
        if serde_json::from_value::<T>(Value::Object(trial_map)).is_ok() {
            base_map.insert(k.clone(), coerced);
        }
    }
    serde_json::from_value::<T>(Value::Object(base_map)).unwrap_or(default_val)
}

fn sanitize_brand_icon(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 * 1024 {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let allowed_prefix = [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/jpg;base64,",
        "data:image/webp;base64,",
        "data:image/gif;base64,",
        "data:image/svg+xml;base64,",
    ]
    .iter()
    .any(|p| lower.starts_with(p));
    if !allowed_prefix {
        return String::new();
    }
    if let Some((_, b64)) = trimmed.split_once(";base64,") {
        if !b64.is_empty()
            && b64
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'\r' | b'\n'))
        {
            return trimmed.to_string();
        }
    }
    String::new()
}

fn load_settings_from_disk(latch_home: &Path) -> AppSettings {
    for name in ["gui-settings.json", "settings.json"] {
        let p = latch_home.join(name);
        if let Ok(raw) = fs::read_to_string(&p) {
            let trimmed = raw.trim_start_matches('\u{feff}');
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                let mut merged = merge_json_tolerant(&val, AppSettings::default());
                merged.ui_scale = merged.ui_scale.clamp(80, 135);
                merged.max_log_lines = merged.max_log_lines.clamp(50, 5000);
                merged.brand_icon = sanitize_brand_icon(&merged.brand_icon);
                return merged;
            }
        }
    }
    AppSettings::default()
}

fn safe_instance_file_stem(id: &str) -> Option<String> {
    let clean: String = id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if clean.is_empty() || clean != id.trim() {
        None
    } else {
        Some(clean)
    }
}

fn write_json_atomic(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let seq = INST_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = PathBuf::from(format!(
        "{}.{}-{}-{seq}.tmp",
        path.display(),
        std::process::id(),
        unix_ms()
    ));
    if fs::write(&tmp, text).is_ok() {
        if fs::rename(&tmp, path).is_err() {
            if fs::write(path, text).is_err() {
                let _ = fs::remove_file(&tmp);
                return;
            }
            let _ = fs::remove_file(&tmp);
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

fn save_settings_to_disk(latch_home: &Path, settings: &AppSettings) {
    let _ = fs::create_dir_all(latch_home);
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        write_json_atomic(&latch_home.join("gui-settings.json"), &text);
    }
}

fn load_archived_from_disk(latch_home: &Path) -> Vec<Value> {
    for name in ["gui-archived-conversations.json", "archived-conversations.json"] {
        let p = latch_home.join(name);
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                if let Some(arr) = parsed
                    .get("archived")
                    .and_then(Value::as_array)
                    .or_else(|| parsed.as_array())
                {
                    let mut compacted = false;
                    let mut out = arr.clone();
                    for rec in &mut out {
                        if let Some(snaps) = rec
                            .as_object_mut()
                            .and_then(|o| o.get_mut("stepSnapshots"))
                            .and_then(Value::as_array_mut)
                        {
                            for snap in snaps.iter_mut() {
                                if let Some(so) = snap.as_object_mut() {
                                    let had_before = so.remove("beforeContent").is_some();
                                    let had_after = so.remove("afterContent").is_some();
                                    if had_before || had_after {
                                        compacted = true;
                                    }
                                }
                            }
                        }
                    }
                    if compacted {
                        save_archived_to_disk(latch_home, &out);
                    }
                    return out;
                }
            }
        }
    }
    Vec::new()
}

fn save_archived_to_disk(latch_home: &Path, archived: &[Value]) {
    let _ = fs::create_dir_all(latch_home);
    if let Ok(text) = serde_json::to_string_pretty(&json!({ "archived": archived })) {
        write_json_atomic(&latch_home.join("gui-archived-conversations.json"), &text);
    }
}

fn load_instances_from_disk(
    latch_home: &Path,
    context_store_dir: &Path,
    settings: &AppSettings,
) -> (HashMap<String, InstanceRuntime>, Vec<String>) {
    let mut map = HashMap::new();
    let mut order = Vec::new();
    let p = latch_home.join("gui-instances.json");
    let Ok(raw) = fs::read_to_string(&p) else {
        return (map, order);
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return (map, order);
    };
    let Some(arr) = parsed
        .get("instances")
        .and_then(Value::as_array)
        .or_else(|| parsed.as_array())
    else {
        return (map, order);
    };

    for item in arr {
        let cfg = merge_json_tolerant(item, InstanceConfig::default());
        if cfg.id.is_empty() || cfg.project_dir.is_empty() {
            continue;
        }
        let id = cfg.id.clone();
        let mut rt = create_runtime_state(cfg, settings);
        load_history_for_instance(latch_home, &mut rt);
        load_conversations_for_instance(latch_home, &mut rt);
        // Hydrate any orphan checkpoint conversations
        for folder in &rt.config.folders.clone() {
            for cp in collect_checkpoints_for_folder(context_store_dir, folder) {
                let cid = cp
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| cp.get("shortId").and_then(Value::as_str))
                    .or_else(|| cp.get("id").and_then(Value::as_str));
                if let Some(cid) = cid {
                    if !rt.conversations.contains_key(cid) {
                        rt.conversations.insert(
                            cid.to_string(),
                            json!({
                                "id": cid,
                                "title": cp.get("title").and_then(Value::as_str).unwrap_or(cid),
                                "folder": cp.get("folder").and_then(Value::as_str).unwrap_or(folder),
                                "createdAt": cp.get("createdAt").and_then(Value::as_u64).unwrap_or_else(unix_ms),
                                "updatedAt": cp.get("createdAt").and_then(Value::as_u64).unwrap_or_else(unix_ms),
                                "steps": [],
                                "plan": [],
                                "latestCheckpointId": cp.get("id").and_then(Value::as_str).unwrap_or(""),
                                "latestShortId": cp.get("shortId").and_then(Value::as_str).unwrap_or(cid),
                                "legacyIds": [],
                                "summaryPreview": cp.get("summaryPreview").and_then(Value::as_str).unwrap_or("")
                            }),
                        );
                    }
                }
            }
        }
        map.insert(id.clone(), rt);
        order.push(id);
    }
    (map, order)
}

fn save_instances_to_disk(
    latch_home: &Path,
    instances: &HashMap<String, InstanceRuntime>,
    order: &[String],
) {
    let _ = fs::create_dir_all(latch_home);
    let list: Vec<&InstanceConfig> = order
        .iter()
        .filter_map(|id| instances.get(id).map(|i| &i.config))
        .collect();
    if let Ok(text) = serde_json::to_string_pretty(&json!({ "instances": list })) {
        write_json_atomic(&latch_home.join("gui-instances.json"), &text);
    }
}

fn load_history_for_instance(latch_home: &Path, inst: &mut InstanceRuntime) {
    let Some(stem) = safe_instance_file_stem(&inst.config.id) else {
        return;
    };
    let p = latch_home.join("gui-history").join(format!("{stem}.json"));
    if let Ok(raw) = fs::read_to_string(&p) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
            if let Some(arr) = parsed.get("history").and_then(Value::as_array) {
                inst.history = arr.iter().take(MAX_HISTORY_ENTRIES).cloned().collect();
            }
        }
    }
}

fn save_history_for_instance(latch_home: &Path, inst: &InstanceRuntime) {
    let Some(stem) = safe_instance_file_stem(&inst.config.id) else {
        return;
    };
    let dir = latch_home.join("gui-history");
    let _ = fs::create_dir_all(&dir);
    let slice: Vec<&Value> = inst.history.iter().take(MAX_HISTORY_ENTRIES).collect();
    if let Ok(text) = serde_json::to_string_pretty(&json!({ "history": slice })) {
        write_json_atomic(&dir.join(format!("{stem}.json")), &text);
    }
}

fn load_conversations_for_instance(latch_home: &Path, inst: &mut InstanceRuntime) {
    let Some(stem) = safe_instance_file_stem(&inst.config.id) else {
        return;
    };
    let p = latch_home
        .join("gui-conversations")
        .join(format!("{stem}.json"));
    if let Ok(raw) = fs::read_to_string(&p) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
            if let Some(arr) = parsed.get("conversations").and_then(Value::as_array) {
                for c in arr {
                    if let Some(cid) = c.get("id").and_then(Value::as_str) {
                        inst.conversations.insert(cid.to_string(), c.clone());
                    }
                }
            }
        }
    }
}

fn save_conversations_for_instance(latch_home: &Path, inst: &InstanceRuntime) {
    let Some(stem) = safe_instance_file_stem(&inst.config.id) else {
        return;
    };
    let dir = latch_home.join("gui-conversations");
    let _ = fs::create_dir_all(&dir);
    let list: Vec<Value> = inst
        .conversations
        .values()
        .map(|c| {
            let mut out = c.clone();
            if let Some(obj) = out.as_object_mut() {
                if let Some(steps) = obj.get_mut("steps").and_then(Value::as_array_mut) {
                    if steps.len() > 150 {
                        let excess = steps.len() - 150;
                        steps.drain(0..excess);
                    }
                }
            }
            out
        })
        .collect();
    if let Ok(text) = serde_json::to_string_pretty(&json!({ "conversations": list })) {
        write_json_atomic(&dir.join(format!("{stem}.json")), &text);
    }
}

fn discover_native_mcp_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "latch-desktop.exe"
    } else {
        "latch-desktop"
    };
    if let Ok(cur) = std::env::current_exe() {
        let stem = cur
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if stem == "latch-desktop" || stem == "latch" || stem.starts_with("latch-") {
            return Some(cur);
        }
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return Some(sibling);
            }
            if let Some(parent) = dir.parent() {
                let up = parent.join(exe_name);
                if up.is_file() {
                    return Some(up);
                }
            }
        }
    }
    let manifest_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    for profile in ["release", "debug"] {
        let cand = manifest_root.join("target").join(profile).join(exe_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn resolve_mcp_launch_spec(_server_script: Option<&Path>) -> Result<(String, Vec<String>), String> {
    if let Ok(custom) = std::env::var("LATCH_MCP_CMD") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let parts = split_cmd_line(trimmed);
            if !parts.is_empty() {
                return Ok((parts[0].clone(), parts[1..].to_vec()));
            }
        }
    }
    if let Some(native_exe) = discover_native_mcp_binary() {
        return Ok((
            native_exe.to_string_lossy().into_owned(),
            vec!["--mcp-server".to_string()],
        ));
    }
    Err(
        "Could not locate native latch-desktop MCP server binary. Build latch-desktop or set LATCH_MCP_CMD."
            .to_string(),
    )
}

fn split_cmd_line(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn kill_pid_tree(pid: u32) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let group_ok = std::process::Command::new("kill")
            .args(["-TERM", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !group_ok {
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn call_mcp_http(port: u16, token: &str, tool: &str, args: Value) -> (u16, Value) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let body = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": args }
        }))
        .unwrap();
        let req = format!(
            "POST /mcp HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf);
        let (head, body_part) = text.split_once("\r\n\r\n").unwrap();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let parsed = serde_json::from_str(body_part).unwrap_or(Value::Null);
        (status, parsed)
    }

    #[tokio::test]
    async fn full_lifecycle_with_native_mcp_over_control_stdio() {
        let tmp = std::env::temp_dir().join(format!("latch-inst-test-{}", generate_auth_token()));
        let home = tmp.join("home");
        let proj = tmp.join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&proj).unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(home.clone()),
            None,
            String::new(),
            None,
        );

        // 1. Create instance (default approval mode so delete_file asks approval)
        let inst = mgr
            .add_instance(&json!({
                "projectDir": proj.to_string_lossy(),
                "name": "RustPhase2b",
                "approvalMode": "default",
                "autoStart": false
            }))
            .unwrap();
        let id = inst["id"].as_str().unwrap().to_string();
        let port = inst["port"].as_u64().unwrap() as u16;
        let token = inst["authToken"].as_str().unwrap().to_string();

        // Verify persistence
        assert!(home.join("gui-instances.json").is_file());

        // 2. Start instance over --control-stdio and wait for online
        mgr.start_instance(&id, false).await.unwrap();
        let mut online = false;
        for _ in 0..80 {
            if mgr
                .get_instance(&id)
                .and_then(|v| v["serverStatus"].as_str().map(|s| s == "online"))
                .unwrap_or(false)
            {
                online = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(online, "MCP server did not become online via --control-stdio");
        let port = mgr
            .get_instance(&id)
            .and_then(|v| v["port"].as_u64())
            .unwrap_or(port as u64) as u16;

        // 3. write_file + edit_file emit live activity & history
        let (st, res_w) = call_mcp_http(
            port,
            &token,
            "write_file",
            json!({ "path": "demo.txt", "content": "alpha\nbeta\n" }),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(res_w["result"]["isError"], false);

        let (st, res_e) = call_mcp_http(
            port,
            &token,
            "edit_file",
            json!({ "path": "demo.txt", "target": "beta", "replacement": "BETA" }),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(res_e["result"]["isError"], false);

        // Wait briefly for activity NDJSON to land
        tokio::time::sleep(Duration::from_millis(120)).await;
        let snap = mgr.get_instance(&id).unwrap();
        assert!(snap["liveFiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "demo.txt"));

        // 4. revert_file over NDJSON restores original content
        let rev = mgr.revert_file(&id, "demo.txt").await;
        assert_eq!(rev["ok"], true);
        assert_eq!(
            fs::read_to_string(proj.join("demo.txt")).unwrap(),
            "alpha\nbeta\n"
        );

        // 5. delete_file triggers approval-request -> deny keeps file, approve deletes file
        let tok_deny = token.clone();
        let del_deny = tokio::spawn(async move {
            call_mcp_http(
                port,
                &tok_deny,
                "delete_file",
                json!({ "path": "demo.txt" }),
            )
            .await
        });
        let mut approval_id = Value::Null;
        for _ in 0..60 {
            if let Some(a) = mgr
                .get_instance(&id)
                .and_then(|v| v["approvals"].as_array().and_then(|arr| arr.first().cloned()))
            {
                approval_id = a["id"].clone();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!approval_id.is_null(), "expected approval-request over NDJSON");
        assert!(mgr.answer_approval(&id, &approval_id, false, ""));
        let (_, deny_res) = del_deny.await.unwrap();
        assert_eq!(deny_res["result"]["isError"], true);
        assert!(proj.join("demo.txt").exists());

        let tok_allow = token.clone();
        let del_allow = tokio::spawn(async move {
            call_mcp_http(
                port,
                &tok_allow,
                "delete_file",
                json!({ "path": "demo.txt" }),
            )
            .await
        });
        let mut approval_id2 = Value::Null;
        for _ in 0..60 {
            if let Some(a) = mgr
                .get_instance(&id)
                .and_then(|v| v["approvals"].as_array().and_then(|arr| arr.first().cloned()))
            {
                approval_id2 = a["id"].clone();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!approval_id2.is_null());
        assert!(mgr.answer_approval(&id, &approval_id2, true, ""));
        let (_, allow_res) = del_allow.await.unwrap();
        assert_eq!(allow_res["result"]["isError"], false);
        assert!(!proj.join("demo.txt").exists());

        // 6. Live token rotation invalidates old token and accepts new token
        let rotated = mgr.regenerate_auth_token(&id).unwrap();
        let new_token = rotated["authToken"].as_str().unwrap().to_string();
        assert_ne!(new_token, token);
        tokio::time::sleep(Duration::from_millis(120)).await;
        let (st_old, _) = call_mcp_http(port, &token, "list_directory", json!({ "path": "." })).await;
        assert_eq!(st_old, 401);
        let (st_new, _) =
            call_mcp_http(port, &new_token, "list_directory", json!({ "path": "." })).await;
        assert_eq!(st_new, 200);

        // 7. Clean shutdown
        mgr.shutdown().await;
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn enforces_approval_prefix_match_forbidden_roots_and_offline_revert_jail() {
        let tmp = std::env::temp_dir().join(format!("latch-inst-sec-{}", generate_auth_token()));
        let home = tmp.join("home");
        let proj = tmp.join("proj");
        let outside = tmp.join("outside.txt");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&proj).unwrap();
        fs::write(&outside, "ORIGINAL_OUTSIDE").unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(home.clone()),
            None,
            String::new(),
            None,
        );
        let added = mgr
            .add_instance(&json!({
                "projectDir": proj.to_string_lossy(),
                "name": "SecTest",
                "autoStart": false
            }))
            .unwrap();
        let id = added["id"].as_str().unwrap().to_string();

        // add_instance and add_folder_to_instance reject regular files and forbidden user/drive roots
        assert!(mgr
            .add_instance(&json!({
                "projectDir": outside.to_string_lossy(),
                "autoStart": false
            }))
            .is_err());
        assert!(mgr
            .add_folder_to_instance(&id, &outside.to_string_lossy())
            .is_err());
        if let Ok(user_home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
            assert!(mgr.add_folder_to_instance(&id, &user_home).is_err());
        }

        // answer_approval rejects forged always_allow_prefix that does not match commandPrefix
        {
            let mut st = mgr.inner.state.lock().unwrap();
            let inst = st.instances.get_mut(&id).unwrap();
            inst.approvals.push(json!({
                "id": 99,
                "action": "Run command",
                "detail": "npm test",
                "commandPrefix": "npm test"
            }));
        }
        assert!(mgr.answer_approval(&id, &json!(99), true, "python"));
        let inst_after = mgr.get_instance(&id).unwrap();
        assert!(
            inst_after["allowedCommands"]
                .as_array()
                .unwrap()
                .is_empty(),
            "forged prefix must not be persisted"
        );

        // Offline revert_single_step rejects snapshots targeting files outside active folders
        let snap_dir = home.join("gui-snapshots").join("conv-sec");
        fs::create_dir_all(&snap_dir).unwrap();
        fs::write(
            snap_dir.join("step-1.json"),
            json!({
                "stepId": "step-1",
                "absPath": outside.to_string_lossy(),
                "op": "modify",
                "existedBefore": true,
                "beforeContent": "TAMPERED"
            })
            .to_string(),
        )
        .unwrap();
        let rev = mgr.revert_single_step(&id, "conv-sec", "step-1").await;
        assert_eq!(rev["ok"], false);
        assert_eq!(fs::read_to_string(&outside).unwrap(), "ORIGINAL_OUTSIDE");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolve_mcp_launch_spec_prefers_native_binary_when_available() {
        let prev_cmd = std::env::var("LATCH_MCP_CMD").ok();
        std::env::remove_var("LATCH_MCP_CMD");

        let spec = resolve_mcp_launch_spec(None);
        if discover_native_mcp_binary().is_some() {
            let (prog, args) = spec.expect("expected native latch-desktop launch spec");
            assert!(
                prog.to_ascii_lowercase().contains("latch-desktop")
                    || prog.to_ascii_lowercase().contains("latch"),
                "unexpected program: {prog}"
            );
            assert_eq!(args, vec!["--mcp-server"]);
        }

        if let Some(v) = prev_cmd {
            std::env::set_var("LATCH_MCP_CMD", v);
        }
    }

    #[test]
    fn tolerant_settings_load_and_slim_step_serialization() {
        let tmp = std::env::temp_dir().join(format!("vb-tol-test-{}", generate_auth_token()));
        fs::create_dir_all(&tmp).unwrap();
        // Mix valid settings with a null field, float uiScale, and an unknown extra key
        fs::write(
            tmp.join("gui-settings.json"),
            r#"{
                "brandTitle": "Latch",
                "uiScale": 105.0,
                "defaultApprovalMode": "turbo",
                "defaultTunnelProvider": "tailscale",
                "lanControlEnabled": true,
                "minimizeToTray": true,
                "tailscalePath": null,
                "unknownExtraFlag": 123
            }"#,
        )
        .unwrap();

        let loaded = load_settings_from_disk(&tmp);
        assert_eq!(loaded.ui_scale, 105);
        assert_eq!(loaded.default_approval_mode, "turbo");
        assert_eq!(loaded.default_tunnel_provider, "tailscale");
        assert!(loaded.lan_control_enabled);
        assert!(loaded.minimize_to_tray);

        // Verify serialize_instance strips inline diff blobs while keeping metadata
        let mut cfg = InstanceConfig::default();
        cfg.id = "inst-slim".to_string();
        cfg.project_dir = tmp.to_string_lossy().into_owned();
        cfg.folders = vec![cfg.project_dir.clone()];
        let mut rt = create_runtime_state(cfg, &loaded);
        rt.conversations.insert(
            "CONV-SLIM".to_string(),
            json!({
                "id": "CONV-SLIM",
                "title": "Big Diff Conv",
                "folder": tmp.to_string_lossy(),
                "updatedAt": 1000,
                "steps": [{
                    "id": "step-1",
                    "index": 1,
                    "op": "modify",
                    "path": "a.txt",
                    "diff": "x".repeat(50_000),
                    "beforeContent": "old",
                    "afterContent": "new"
                }]
            }),
        );
        let ser = serialize_instance(&rt, &tmp, false);
        let step0 = &ser["conversations"][0]["steps"][0];
        assert_eq!(step0["id"], "step-1");
        assert!(step0.get("diff").is_none());
        assert!(step0.get("beforeContent").is_none());
        assert!(step0.get("afterContent").is_none());

        // Verify brandIcon sanitization rejects external/script URLs
        assert!(sanitize_brand_icon("https://evil.example/tracker.png").is_empty());
        assert!(sanitize_brand_icon("javascript:alert(1)").is_empty());
        assert!(sanitize_brand_icon("data:text/html;base64,PHNjcmlwdD4=").is_empty());
        assert_eq!(
            sanitize_brand_icon("data:image/png;base64,iVBORw0KGgo="),
            "data:image/png;base64,iVBORw0KGgo="
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn workspace_intel_returns_folder_git_and_rule_filepath() {
        let tmp = std::env::temp_dir().join(format!("latch-intel-test-{}", generate_auth_token()));
        let home = tmp.join("home");
        let dir_a = tmp.join("wsA");
        let dir_b = tmp.join("wsB");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::write(dir_a.join(".latchrules"), "# Latch rules\n").unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(home),
            None,
            String::new(),
            None,
        );

        let single = mgr.get_workspace_intel(&json!(dir_a.to_string_lossy()));
        assert_eq!(single["folder"].as_str(), Some(dir_a.to_string_lossy().as_ref()));
        assert!(single["git"].is_object());
        let rules = single["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["name"], ".latchrules");
        assert!(rules[0]["filePath"].as_str().unwrap_or("").ends_with(".latchrules"));

        let multi = mgr.get_workspace_intel(&json!([
            dir_a.to_string_lossy(),
            dir_b.to_string_lossy()
        ]));
        assert_eq!(multi["folder"], "all");
        assert_eq!(multi["folders"].as_array().unwrap().len(), 2);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn storage_hygiene_prunes_orphans_trash_and_cleans_snapshots_on_archive_and_delete() {
        let tmp = std::env::temp_dir().join(format!("latch-hygiene-test-{}", generate_auth_token()));
        let home = tmp.join("home");
        let proj = tmp.join("proj");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&proj).unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(home.clone()),
            None,
            String::new(),
            None,
        );
        let inst = mgr
            .add_instance(&json!({
                "projectDir": proj.to_string_lossy(),
                "name": "HygieneProj",
                "autoStart": false
            }))
            .unwrap();
        let inst_id = inst["id"].as_str().unwrap().to_string();

        let conv_a = mgr
            .create_conversation(&inst_id, "Archive Conv", &proj.to_string_lossy())
            .unwrap();
        let conv_b = mgr
            .create_conversation(&inst_id, "Delete Conv", &proj.to_string_lossy())
            .unwrap();
        let conv_a_id = conv_a["id"].as_str().unwrap().to_string();
        let conv_b_id = conv_b["id"].as_str().unwrap().to_string();

        // Seed disk snapshots for convA, convB, and an orphan conversation
        let snap_a_dir = home.join("gui-snapshots").join(&conv_a_id);
        let snap_b_dir = home.join("gui-snapshots").join(&conv_b_id);
        let orphan_dir = home.join("gui-snapshots").join("CONV-ORPHAN");
        fs::create_dir_all(&snap_a_dir).unwrap();
        fs::create_dir_all(&snap_b_dir).unwrap();
        fs::create_dir_all(&orphan_dir).unwrap();
        fs::write(
            snap_a_dir.join("step-a1.json"),
            json!({
                "stepId": "step-a1",
                "relPath": "app.js",
                "op": "modify",
                "beforeContent": "const x = 1;\n".repeat(100),
                "afterContent": "const x = 2;\n".repeat(100),
                "diff": "--- a/app.js\n+++ b/app.js\n-const x = 1;\n+const x = 2;"
            })
            .to_string(),
        )
        .unwrap();
        fs::write(snap_b_dir.join("step-b1.json"), r#"{"stepId":"step-b1","diff":"+b"}"#).unwrap();
        fs::write(orphan_dir.join("s1.json"), r#"{"stepId":"s1","diff":"orphan"}"#).unwrap();

        // Attach step-a1 to convA
        {
            let mut st = mgr.inner.state.lock().unwrap();
            let rt = st.instances.get_mut(&inst_id).unwrap();
            let c = rt.conversations.get_mut(&conv_a_id).unwrap();
            c["steps"] = json!([{ "id": "step-a1", "path": "app.js", "op": "modify" }]);
        }

        // Seed an expired trash entry (> 7 days old)
        let old_trash = home.join("trash").join("2026-01-01T00-00-00-000Z");
        fs::create_dir_all(&old_trash).unwrap();
        fs::write(old_trash.join("stale.txt"), "expired trash").unwrap();
        let past = std::time::SystemTime::now() - Duration::from_secs(14 * 24 * 60 * 60);
        let times = fs::FileTimes::new().set_modified(past);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            let dir_handle = fs::OpenOptions::new()
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(&old_trash)
                .unwrap();
            dir_handle.set_times(times).unwrap();
        }
        #[cfg(not(windows))]
        {
            let dir_handle = fs::File::open(&old_trash).unwrap();
            dir_handle.set_times(times).unwrap();
        }

        // 1. Archiving convA removes gui-snapshots/<convA>, strips before/afterContent, and restores diff
        let arch = mgr.archive_conversation(&inst_id, &conv_a_id).unwrap();
        assert!(!snap_a_dir.exists(), "archive_conversation must delete gui-snapshots/<convA>");
        let arch_snaps = arch["stepSnapshots"].as_array().unwrap();
        assert_eq!(arch_snaps.len(), 1);
        assert!(arch_snaps[0].get("beforeContent").is_none());
        assert!(arch_snaps[0].get("afterContent").is_none());
        assert!(arch_snaps[0]["diff"].as_str().unwrap().contains("+const x = 2;"));

        let archive_id = arch["archiveId"].as_str().unwrap().to_string();
        let restored = mgr
            .restore_archived_conversation(&archive_id, &inst_id, false)
            .unwrap();
        assert_eq!(restored["id"], conv_a_id);
        let diff = mgr.get_step_diff(&conv_a_id, "step-a1", &inst_id);
        assert!(diff["diff"].as_str().unwrap_or("").contains("+const x = 2;"));

        // 2. run_storage_hygiene removes orphan snapshot dir and expired trash while keeping active convs
        let report = mgr.run_storage_hygiene(0);
        assert!(report.orphan_snapshot_dirs_removed >= 1);
        assert!(!orphan_dir.exists(), "orphan snapshot dir must be pruned");
        assert!(snap_b_dir.exists(), "active convB snapshot dir must remain");
        assert!(report.trash_entries_removed >= 1);
        assert!(!old_trash.exists(), "expired trash entry must be pruned");

        // 3. delete_instance removes gui-snapshots for its conversations
        assert!(mgr.delete_instance(&inst_id).await);
        assert!(!snap_b_dir.exists(), "delete_instance must delete convB snapshots");
        assert!(!snap_a_dir.exists(), "delete_instance must delete restored convA snapshots");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn caps_exited_commands_and_clamps_max_log_lines() {
        let tmp = std::env::temp_dir().join(format!("latch-caps-test-{}", generate_auth_token()));
        let home = tmp.join("home");
        let proj = tmp.join("proj");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&proj).unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(home.clone()),
            None,
            String::new(),
            None,
        );
        let inst = mgr
            .add_instance(&json!({
                "projectDir": proj.to_string_lossy(),
                "name": "CapsProj",
                "autoStart": false
            }))
            .unwrap();
        let inst_id = inst["id"].as_str().unwrap().to_string();

        // 1. max_log_lines clamps to 50..=5000 and trims existing logs when lowered
        let (hi, _) = mgr.update_settings(json!({ "maxLogLines": 99999 }), false);
        assert_eq!(hi["maxLogLines"], 5000);

        {
            let mut st = mgr.inner.state.lock().unwrap();
            let rt = st.instances.get_mut(&inst_id).unwrap();
            for i in 0..120 {
                let _ = push_log_entry(rt, "system", "info", &format!("log {i}"), 5000);
            }
            assert!(rt.logs.len() >= 120);
        }

        let (lo, _) = mgr.update_settings(json!({ "maxLogLines": 5 }), false);
        assert_eq!(lo["maxLogLines"], 50);
        {
            let st = mgr.inner.state.lock().unwrap();
            let rt = st.instances.get(&inst_id).unwrap();
            assert_eq!(rt.logs.len(), 50);
        }

        // 2. Exited commands are capped at MAX_EXITED_COMMANDS while running commands stay untouched
        {
            let mut st = mgr.inner.state.lock().unwrap();
            let rt = st.instances.get_mut(&inst_id).unwrap();
            rt.commands.insert(
                "run-1".to_string(),
                json!({ "id": "run-1", "status": "running", "startTime": 1 }),
            );
            rt.commands.insert(
                "run-2".to_string(),
                json!({ "id": "run-2", "status": "running", "startTime": 2 }),
            );
            for i in 0..65u64 {
                rt.commands.insert(
                    format!("cmd-{i:03}"),
                    json!({
                        "id": format!("cmd-{i:03}"),
                        "status": "exited",
                        "startTime": 100 + i,
                        "endTime": 200 + i
                    }),
                );
            }
            prune_exited_commands(rt);
            assert!(rt.commands.contains_key("run-1"));
            assert!(rt.commands.contains_key("run-2"));
            let exited_count = rt
                .commands
                .values()
                .filter(|c| c.get("status").and_then(Value::as_str) != Some("running"))
                .count();
            assert_eq!(exited_count, MAX_EXITED_COMMANDS);
            assert!(!rt.commands.contains_key("cmd-000"), "oldest exited command should be dropped");
            assert!(rt.commands.contains_key("cmd-064"), "newest exited command should be kept");
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn clear_exited_commands_matches_subfolders_and_blocks_snapshot_resurrection() {
        let tmp = std::env::temp_dir().join(format!("latch-clear-cmd-{}", generate_auth_token()));
        let home = tmp.join("home");
        let proj_a = tmp.join("proj_a");
        let proj_a_sub = proj_a.join("nested").join("sub");
        let proj_b = tmp.join("proj_b");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&proj_a_sub).unwrap();
        fs::create_dir_all(&proj_b).unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(home.clone()),
            None,
            String::new(),
            None,
        );
        let inst = mgr
            .add_instance(&json!({
                "projectDir": proj_a.to_string_lossy(),
                "folders": [proj_a.to_string_lossy(), proj_b.to_string_lossy()],
                "name": "ClearProj",
                "autoStart": false
            }))
            .unwrap();
        let inst_id = inst["id"].as_str().unwrap().to_string();

        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<Value>();
        {
            let mut st = mgr.inner.state.lock().unwrap();
            let rt = st.instances.get_mut(&inst_id).unwrap();
            rt.running = Some(RunningProc {
                pid: None,
                control_tx: ctrl_tx,
            });
            rt.commands.insert(
                "cmd-sub".to_string(),
                json!({
                    "id": "cmd-sub",
                    "command": "echo sub",
                    "cwd": proj_a_sub.to_string_lossy().replace('\\', "/"),
                    "status": "exited",
                    "startTime": 10,
                    "endTime": 20
                }),
            );
            rt.commands.insert(
                "cmd-b".to_string(),
                json!({
                    "id": "cmd-b",
                    "command": "echo b",
                    "cwd": proj_b.to_string_lossy(),
                    "status": "exited",
                    "startTime": 11,
                    "endTime": 21
                }),
            );
            rt.commands.insert(
                "cmd-run".to_string(),
                json!({
                    "id": "cmd-run",
                    "command": "sleep 99",
                    "cwd": proj_a.to_string_lossy(),
                    "status": "running",
                    "startTime": 12,
                    "endTime": Value::Null
                }),
            );
        }

        let removed = mgr.clear_exited_commands(&inst_id, &proj_a.to_string_lossy());
        assert_eq!(removed, 1, "should clear exited command in subfolder of proj_a");

        let msg = ctrl_rx.try_recv().expect("should emit clear-jobs control message");
        assert_eq!(msg["type"], "clear-jobs");
        assert_eq!(msg["ids"], json!(["cmd-sub"]));

        {
            let mut st = mgr.inner.state.lock().unwrap();
            let rt = st.instances.get_mut(&inst_id).unwrap();
            assert!(!rt.commands.contains_key("cmd-sub"));
            assert!(rt.commands.contains_key("cmd-b"));
            assert!(rt.commands.contains_key("cmd-run"));

            // Stale snapshot after sleep/wake must not resurrect cleared cmd-sub,
            // while still admitting brand-new cmd-new.
            apply_snapshot(
                rt,
                &json!({
                    "commands": [
                        { "id": "cmd-sub", "status": "exited", "cwd": proj_a_sub.to_string_lossy() },
                        { "id": "cmd-new", "status": "exited", "cwd": proj_a.to_string_lossy() },
                        { "id": "cmd-run", "status": "running", "cwd": proj_a.to_string_lossy() }
                    ]
                }),
            );
            assert!(!rt.commands.contains_key("cmd-sub"), "cleared command must not reappear on snapshot");
            assert!(rt.commands.contains_key("cmd-new"), "new command should still appear from snapshot");
            assert!(rt.commands.contains_key("cmd-run"));

            // Clearing cleared_command_ids on restart allows ID reuse cleanly.
            rt.cleared_command_ids.clear();
            apply_snapshot(
                rt,
                &json!({
                    "commands": [
                        { "id": "cmd-sub", "status": "running", "cwd": proj_a.to_string_lossy() }
                    ]
                }),
            );
            assert!(rt.commands.contains_key("cmd-sub"));
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn rotate_tailscale_path_updates_prefix_urls_and_emits_control_msg() {
        let tmp = std::env::temp_dir().join(format!("latch-ts-path-{}", generate_auth_token()));
        let home = tmp.join("home");
        let proj = tmp.join("proj");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&proj).unwrap();

        // Point tailscalePath at a non-executable dummy file so the test never invokes real tailscale.
        let dummy_ts = tmp.join("dummy-tailscale.txt");
        fs::write(&dummy_ts, b"").unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(home.clone()),
            None,
            String::new(),
            None,
        );
        let _ = mgr.update_settings(
            json!({ "tailscalePath": dummy_ts.to_string_lossy() }),
            false,
        );

        let inst_ts = mgr
            .add_instance(&json!({
                "projectDir": proj.to_string_lossy(),
                "name": "TsProj",
                "autoStart": false
            }))
            .unwrap();
        let ts_id = inst_ts["id"].as_str().unwrap().to_string();
        mgr.set_tunnel_provider(&ts_id, "tailscale").unwrap();

        let inst_cf = mgr
            .add_instance(&json!({
                "projectDir": proj.to_string_lossy(),
                "name": "CfProj",
                "autoStart": false
            }))
            .unwrap();
        let cf_id = inst_cf["id"].as_str().unwrap().to_string();

        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<Value>();
        {
            let mut st = mgr.inner.state.lock().unwrap();
            let rt = st.instances.get_mut(&ts_id).unwrap();
            rt.config.last_public_url = "https://reytr-pc.tailnet.ts.net".to_string();
            rt.public_url = "https://reytr-pc.tailnet.ts.net".to_string();
            rt.running = Some(RunningProc {
                pid: None,
                control_tx: ctrl_tx,
            });
        }

        let err_cf = mgr.rotate_tailscale_path(Some(&cf_id), "").await;
        assert_eq!(err_cf["ok"], false);
        assert!(err_cf["error"]
            .as_str()
            .unwrap_or("")
            .contains("not using Tailscale"));

        let err_missing = mgr.rotate_tailscale_path(Some("missing"), "").await;
        assert_eq!(err_missing["ok"], false);
        assert!(err_missing["error"]
            .as_str()
            .unwrap_or("")
            .contains("not found"));

        let err_bad = mgr.rotate_tailscale_path(Some(&ts_id), "///").await;
        assert_eq!(err_bad["ok"], false);
        assert!(err_bad["error"]
            .as_str()
            .unwrap_or("")
            .contains("Invalid URL path"));

        // Custom path rotation (sanitized)
        let custom = mgr.rotate_tailscale_path(Some(&ts_id), "My_Path 1").await;
        assert_eq!(custom["ok"], true, "{custom}");
        assert_eq!(custom["pathPrefix"], "/my_path-1");
        assert_eq!(custom["publicUrl"], "https://reytr-pc.tailnet.ts.net/my_path-1");
        assert!(custom["mcpUrl"]
            .as_str()
            .unwrap_or("")
            .starts_with("https://reytr-pc.tailnet.ts.net/my_path-1/mcp?token="));
        assert_eq!(custom["updatedInstanceIds"], json!([ts_id]));
        let msg = ctrl_rx
            .try_recv()
            .expect("should emit update-public-base-path control message");
        assert_eq!(msg["type"], "update-public-base-path");
        assert_eq!(msg["path"], "/my_path-1");

        let saved: Value =
            serde_json::from_str(&fs::read_to_string(home.join("gui-instances.json")).unwrap())
                .unwrap();
        let saved_ts = saved["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == ts_id)
            .unwrap();
        assert_eq!(saved_ts["tailscalePathPrefix"], "/my_path-1");

        // Drain settings-broadcast messages emitted by update_settings during the first rotation.
        while ctrl_rx.try_recv().is_ok() {}

        // Random rotation across all Tailscale instances replaces previous path without touching Cloudflare
        let rand_res = mgr.rotate_tailscale_path(None, "").await;
        assert_eq!(rand_res["ok"], true, "{rand_res}");
        let new_prefix = rand_res["pathPrefix"].as_str().unwrap();
        assert!(new_prefix.starts_with('/') && new_prefix.len() == 9, "{new_prefix}");
        assert_ne!(new_prefix, "/my_path-1");
        assert_eq!(
            rand_res["publicUrl"],
            format!("https://reytr-pc.tailnet.ts.net{new_prefix}")
        );
        assert_eq!(rand_res["updatedInstanceIds"], json!([ts_id]));
        let msg2 = ctrl_rx
            .try_recv()
            .expect("should emit second update-public-base-path control message");
        assert_eq!(msg2["path"], new_prefix);

        let _ = fs::remove_dir_all(&tmp);
    }
}
