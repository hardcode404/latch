use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Request sent from the WebView `window.latchApi` shim to Rust.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatchInvokeRequest {
    pub id: u64,
    pub channel: String,
    #[serde(default)]
    pub args: Vec<Value>,
}

/// Response returned from Rust to resolve/reject a `window.latchApi` Promise.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatchInvokeResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl LatchInvokeResponse {
    pub fn ok(id: u64, result: Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}

/// Push event emitted from Rust to `window.latchApi.on*` listeners.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatchPushEvent {
    pub channel: String,
    pub payload: Value,
}

/// Toast notification payload consumed verbatim by `ui/toast.html`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastPayload {
    pub id: String,
    pub kind: String,
    pub platform: String,
    pub title: String,
    pub message: String,
    #[serde(default)]
    pub cta_text: String,
    #[serde(default)]
    pub brand_title: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub snippet: String,
    #[serde(default)]
    pub badge: String,
    #[serde(default = "default_true")]
    pub play_sound: bool,
    #[serde(default = "default_preset")]
    pub sound_preset: String,
    #[serde(default = "default_volume")]
    pub volume: u8,
    #[serde(default = "default_toast_duration")]
    pub duration_ms: u64,
    #[serde(default)]
    pub pin_on_timeout: bool,
}

fn default_true() -> bool {
    true
}

fn default_preset() -> String {
    "marimba".to_string()
}

fn default_volume() -> u8 {
    65
}

fn default_toast_duration() -> u64 {
    8500
}

/// Inbound IPC message emitted by `ui/toast.html` via `window.toastApi`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "channel", rename_all = "camelCase")]
pub enum ToastIpcMessage {
    #[serde(rename = "toast:clicked")]
    Clicked { id: String },
    #[serde(rename = "toast:closed")]
    Closed { id: String, reason: String },
    #[serde(rename = "toast:resize")]
    Resize {
        height: f64,
        #[serde(default)]
        dpr: Option<f64>,
        #[serde(rename = "innerWidth", default)]
        inner_width: Option<f64>,
        #[serde(rename = "innerHeight", default)]
        inner_height: Option<f64>,
    },
    #[serde(rename = "toast:rendered")]
    Rendered {
        id: String,
        #[serde(rename = "soundStatus", default)]
        sound_status: String,
    },
    #[serde(rename = "toast:ready")]
    Ready,
}

/// Application settings persisted under `~/.latch/gui-settings.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub brand_title: String,
    pub brand_icon: String,
    pub theme: String,
    pub ui_scale: u32,
    pub context_budget_tokens: u64,
    pub context_warn_pct: u32,
    pub context_urgent_pct: u32,
    pub context_idle_reset_min: u32,
    pub context_image_tokens: u32,
    pub list_dir_max_per_folder: u32,
    pub extra_skill_dirs: Vec<String>,
    pub disabled_skills: Vec<String>,
    pub disabled_rules: Vec<String>,
    pub app_system_instructions: String,
    pub relaxed_tool_hints: bool,
    pub default_approval_mode: String,
    pub default_tunnel_provider: String,
    pub tailscale_path: String,
    pub base_port: u16,
    pub auto_resume_on_boot: bool,
    pub tunnel_health_interval_sec: u32,
    pub auto_checkpoint_sec: u32,
    pub max_log_lines: u32,
    pub notify_link_regen: bool,
    pub weekly_rotation_reminder: bool,
    pub rotation_reminder_days: u32,
    pub last_rotation_reminder_at: u64,
    pub tailscale_domain_rotated_at: u64,
    pub lan_control_enabled: bool,
    pub lan_control_port: u16,
    pub lan_control_password_hash: String,
    pub minimize_to_tray: bool,
    pub enable_browser_tool: bool,
    pub browser_allow_external_urls: bool,
    pub screenshot_resolution: String,
    pub desktop_notifications_enabled: bool,
    pub desktop_notification_sound: bool,
    pub desktop_notification_preset: String,
    pub desktop_notification_done_preset: String,
    pub desktop_notification_volume: u8,
    pub notify_internal_approvals: bool,
    pub external_mcps: Vec<Value>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            brand_title: "Latch".to_string(),
            brand_icon: String::new(),
            theme: "dark".to_string(),
            ui_scale: 100,
            context_budget_tokens: 512_000,
            context_warn_pct: 70,
            context_urgent_pct: 90,
            context_idle_reset_min: 60,
            context_image_tokens: 1000,
            list_dir_max_per_folder: 25,
            extra_skill_dirs: Vec::new(),
            disabled_skills: Vec::new(),
            disabled_rules: Vec::new(),
            app_system_instructions: String::new(),
            relaxed_tool_hints: false,
            default_approval_mode: "default".to_string(),
            default_tunnel_provider: "cloudflare".to_string(),
            tailscale_path: String::new(),
            base_port: 3737,
            auto_resume_on_boot: true,
            tunnel_health_interval_sec: 30,
            auto_checkpoint_sec: 60,
            max_log_lines: 500,
            notify_link_regen: true,
            weekly_rotation_reminder: true,
            rotation_reminder_days: 7,
            last_rotation_reminder_at: 0,
            tailscale_domain_rotated_at: 0,
            lan_control_enabled: false,
            lan_control_port: 3790,
            lan_control_password_hash: String::new(),
            minimize_to_tray: false,
            enable_browser_tool: true,
            browser_allow_external_urls: false,
            screenshot_resolution: "720p".to_string(),
            desktop_notifications_enabled: true,
            desktop_notification_sound: true,
            desktop_notification_preset: "marimba".to_string(),
            desktop_notification_done_preset: "cadence".to_string(),
            desktop_notification_volume: 65,
            notify_internal_approvals: true,
            external_mcps: Vec::new(),
        }
    }
}

/// Parent -> MCP server NDJSON control messages (`--control-stdio`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ParentControlMsg {
    #[serde(rename = "shutdown")]
    Shutdown,
    #[serde(rename = "snapshot-request")]
    SnapshotRequest,
    #[serde(rename = "reconcile-jobs")]
    ReconcileJobs,
    #[serde(rename = "approval-response")]
    ApprovalResponse { id: u64, approved: bool },
    #[serde(rename = "set-approval-mode")]
    SetApprovalMode { mode: String },
    #[serde(rename = "update-auth-token")]
    UpdateAuthToken {
        #[serde(rename = "authToken")]
        auth_token: String,
    },
    #[serde(rename = "revert-request")]
    RevertRequest {
        path: String,
        #[serde(rename = "requestId")]
        request_id: u64,
    },
    #[serde(rename = "job-stop")]
    JobStop { id: String },
    #[serde(rename = "job-input")]
    JobInput { id: String, data: String },
    #[serde(rename = "job-eof")]
    JobEof { id: String },
    #[serde(rename = "clear-jobs")]
    ClearJobs { ids: Vec<String> },
    #[serde(other)]
    Other,
}

/// MCP server -> Parent NDJSON control messages (`--control-stdio`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ServerControlMsg {
    #[serde(rename = "approval-request")]
    ApprovalRequest {
        id: u64,
        action: String,
        #[serde(default)]
        detail: String,
        #[serde(default)]
        reason: String,
        #[serde(rename = "commandPrefix", default)]
        command_prefix: String,
    },
    #[serde(rename = "approval-cancel")]
    ApprovalCancel { id: u64 },
    #[serde(rename = "approval-mode")]
    ApprovalMode { mode: String },
    #[serde(rename = "project-changed")]
    ProjectChanged { path: String },
    #[serde(rename = "revert-result")]
    RevertResult {
        #[serde(rename = "requestId")]
        request_id: u64,
        #[serde(default)]
        path: String,
        ok: bool,
        #[serde(default)]
        remaining: Option<usize>,
        #[serde(default)]
        error: Option<String>,
    },
    #[serde(rename = "snapshot")]
    Snapshot {
        #[serde(default)]
        files: Vec<Value>,
        #[serde(default)]
        commands: Vec<Value>,
    },
    #[serde(rename = "activity")]
    Activity {
        kind: String,
        #[serde(default)]
        ts: u64,
        #[serde(flatten)]
        extra: serde_json::Map<String, Value>,
    },
    #[serde(other)]
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_and_partial_json_roundtrip() {
        let partial = r#"{"brandTitle":"CustomLatch","theme":"light","uiScale":115}"#;
        let parsed: AppSettings = serde_json::from_str(partial).unwrap();
        assert_eq!(parsed.brand_title, "CustomLatch");
        assert_eq!(parsed.theme, "light");
        assert_eq!(parsed.ui_scale, 115);
        assert_eq!(parsed.context_budget_tokens, 512_000);
        assert_eq!(parsed.desktop_notification_preset, "marimba");
    }

    #[test]
    fn toast_ipc_messages_deserialize() {
        let resize: ToastIpcMessage =
            serde_json::from_str(r#"{"channel":"toast:resize","height":128}"#).unwrap();
        match resize {
            ToastIpcMessage::Resize { height, .. } => assert_eq!(height, 128.0),
            other => panic!("unexpected variant: {other:?}"),
        }

        let rendered: ToastIpcMessage = serde_json::from_str(
            r#"{"channel":"toast:rendered","id":"t-1","soundStatus":"scheduled"}"#,
        )
        .unwrap();
        match rendered {
            ToastIpcMessage::Rendered { id, sound_status } => {
                assert_eq!(id, "t-1");
                assert_eq!(sound_status, "scheduled");
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn control_ndjson_roundtrip() {
        let msg = ParentControlMsg::ApprovalResponse {
            id: 7,
            approved: true,
        };
        let wire = serde_json::to_string(&msg).unwrap();
        assert_eq!(wire, r#"{"type":"approval-response","id":7,"approved":true}"#);

        let inbound: ServerControlMsg = serde_json::from_str(
            r#"{"type":"approval-request","id":7,"action":"Delete file","detail":"a.txt","reason":"destructive","commandPrefix":""}"#,
        )
        .unwrap();
        match inbound {
            ServerControlMsg::ApprovalRequest { id, action, .. } => {
                assert_eq!(id, 7);
                assert_eq!(action, "Delete file");
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }
}
