use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use latch_protocol::{LatchInvokeRequest, LatchInvokeResponse, ToastPayload};

use crate::ext_sync::{get_chrome_extension_info, open_browser_extensions_page};
use crate::instances::InstanceManager;
use crate::lan_server::LanControlHandle;
use crate::notifier::NotifyRequest;
use crate::power::execute_system_power_action;

#[derive(Debug, Clone)]
pub enum CoreAction {
    None,
    SetZoom(f64),
    SettingsUpdated {
        theme: String,
        theme_changed: bool,
        brand_title: String,
        minimize_to_tray: bool,
    },
    ShowToast(Box<ToastPayload>),
}

#[derive(Debug, Clone)]
pub struct DispatchOutcome {
    pub response: LatchInvokeResponse,
    pub action: CoreAction,
}

impl DispatchOutcome {
    pub fn ok(id: u64, value: Value) -> Self {
        Self {
            response: LatchInvokeResponse::ok(id, value),
            action: CoreAction::None,
        }
    }

    pub fn ok_with_action(id: u64, value: Value, action: CoreAction) -> Self {
        Self {
            response: LatchInvokeResponse::ok(id, value),
            action,
        }
    }

    pub fn err(id: u64, msg: impl Into<String>) -> Self {
        Self {
            response: LatchInvokeResponse::err(id, msg),
            action: CoreAction::None,
        }
    }
}

/// Core desktop IPC dispatcher backed by `InstanceManager`, `NotifierHandle`, and `LanControlHandle`.
/// Cloneable so async IPC tasks can execute off the GUI thread without blocking `tao`.
#[derive(Clone)]
pub struct CoreState {
    instances: InstanceManager,
    lan: Option<LanControlHandle>,
    ext_source_dir: Option<PathBuf>,
}

impl CoreState {
    pub fn new(
        instances: InstanceManager,
        lan: Option<LanControlHandle>,
        ext_source_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            instances,
            lan,
            ext_source_dir,
        }
    }

    pub fn instances(&self) -> &InstanceManager {
        &self.instances
    }

    pub fn lan(&self) -> Option<&LanControlHandle> {
        self.lan.as_ref()
    }

    pub fn resolved_theme(&self) -> &'static str {
        self.instances.resolved_theme()
    }

    pub async fn dispatch_async(&self, req: LatchInvokeRequest) -> DispatchOutcome {
        let id = req.id;
        let first = req.args.first().cloned().unwrap_or(Value::Null);
        let mgr = &self.instances;

        match req.channel.as_str() {
            "latch:set-zoom-factor" => {
                let factor = first.as_f64().unwrap_or(1.0).clamp(0.8, 1.35);
                DispatchOutcome::ok_with_action(id, json!(factor), CoreAction::SetZoom(factor))
            }
            "latch:get-settings" => DispatchOutcome::ok(id, mgr.get_settings_json()),
            "latch:update-settings" => {
                let patch = first.get("patch").cloned().unwrap_or(first.clone());
                let apply_mode = first
                    .get("applyModeToExisting")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let (updated, theme_changed) = mgr.update_settings(patch, apply_mode);
                if let Some(lan) = &self.lan {
                    let _ = lan.sync_from_settings().await;
                }
                let s = mgr.get_settings_struct();
                let brand_title = if s.brand_title.trim().is_empty() {
                    "Latch".to_string()
                } else {
                    s.brand_title
                };
                let action = CoreAction::SettingsUpdated {
                    theme: mgr.resolved_theme().to_string(),
                    theme_changed,
                    brand_title,
                    minimize_to_tray: s.minimize_to_tray,
                };
                DispatchOutcome::ok_with_action(id, updated, action)
            }
            "latch:list" => DispatchOutcome::ok(id, Value::Array(mgr.list_instances())),
            "latch:add-instance" => match mgr.add_instance(&first) {
                Ok(v) => DispatchOutcome::ok(id, v),
                Err(e) => DispatchOutcome::err(id, e),
            },
            "latch:rename-instance" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let name = first.get("name").and_then(Value::as_str).unwrap_or("");
                match mgr.rename_instance(inst_id, name) {
                    Ok(v) => DispatchOutcome::ok(id, v.unwrap_or(Value::Null)),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:start-instance" => {
                let inst_id = first.as_str().unwrap_or("");
                match mgr.start_instance(inst_id, false).await {
                    Ok(v) => DispatchOutcome::ok(id, v),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:stop-instance" => {
                let inst_id = first.as_str().unwrap_or("");
                let res = mgr.stop_instance(inst_id, true).await;
                DispatchOutcome::ok(id, res.unwrap_or(Value::Null))
            }
            "latch:restart-tunnel" => {
                let inst_id = first.as_str().unwrap_or("");
                match mgr.regenerate_tunnel(inst_id).await {
                    Ok(v) => DispatchOutcome::ok(id, v),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:delete-instance" => {
                let inst_id = first.as_str().unwrap_or("");
                let ok = mgr.delete_instance(inst_id).await;
                DispatchOutcome::ok(id, json!(ok))
            }
            "latch:answer-approval" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let approval_id = first.get("approvalId").cloned().unwrap_or(Value::Null);
                let approved = first
                    .get("approved")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let prefix = first
                    .get("alwaysAllowPrefix")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let ok = mgr.answer_approval(inst_id, &approval_id, approved, prefix);
                DispatchOutcome::ok(id, json!(ok))
            }
            "latch:remove-allowed-command" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let prefix = first.get("prefix").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.remove_allowed_command(inst_id, prefix)))
            }
            "latch:set-approval-mode" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let mode = first.get("mode").and_then(Value::as_str).unwrap_or("default");
                DispatchOutcome::ok(
                    id,
                    mgr.set_approval_mode(inst_id, mode).unwrap_or(Value::Null),
                )
            }
            "latch:set-tunnel-provider" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let provider = first
                    .get("provider")
                    .and_then(Value::as_str)
                    .unwrap_or("cloudflare");
                DispatchOutcome::ok(
                    id,
                    mgr.set_tunnel_provider(inst_id, provider)
                        .unwrap_or(Value::Null),
                )
            }
            "latch:revert-file" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let file_path = first.get("filePath").and_then(Value::as_str).unwrap_or("");
                let res = mgr.revert_file(inst_id, file_path).await;
                DispatchOutcome::ok(id, res)
            }
            "latch:clear-logs" => {
                let inst_id = first.as_str().unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.clear_logs(inst_id)))
            }
            "latch:delete-history-entry" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let entry_id = first.get("entryId").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.delete_history_entry(inst_id, entry_id)))
            }
            "latch:clear-history" => {
                let inst_id = first.as_str().unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.clear_history(inst_id)))
            }
            "latch:add-folder-to-instance" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let folder = first.get("folderPath").and_then(Value::as_str).unwrap_or("");
                match mgr.add_folder_to_instance(inst_id, folder) {
                    Ok(v) => DispatchOutcome::ok(id, v.unwrap_or(Value::Null)),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:remove-folder-from-instance" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let folder = first.get("folderPath").and_then(Value::as_str).unwrap_or("");
                match mgr.remove_folder_from_instance(inst_id, folder) {
                    Ok(v) => DispatchOutcome::ok(id, v.unwrap_or(Value::Null)),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:set-folder-enabled" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let folder = first.get("folderPath").and_then(Value::as_str).unwrap_or("");
                let enabled = first
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                match mgr.set_folder_enabled(inst_id, folder, enabled) {
                    Ok(v) => DispatchOutcome::ok(id, v.unwrap_or(Value::Null)),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:set-active-folder" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let folder = first.get("folderPath").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(
                    id,
                    mgr.set_active_folder(inst_id, folder)
                        .unwrap_or(Value::Null),
                )
            }
            "latch:rollback-conversation" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let conv_id = first
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let to_step = first
                    .get("toStepIndex")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let res = mgr.rollback_conversation(inst_id, conv_id, to_step).await;
                DispatchOutcome::ok(id, res)
            }
            "latch:revert-single-step" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let conv_id = first
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let step_id = first.get("stepId").and_then(Value::as_str).unwrap_or("");
                let res = mgr.revert_single_step(inst_id, conv_id, step_id).await;
                DispatchOutcome::ok(id, res)
            }
            "latch:get-step-diff" => {
                let conv_id = first
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let step_id = first.get("stepId").and_then(Value::as_str).unwrap_or("");
                let inst_id = first.get("instId").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(id, mgr.get_step_diff(conv_id, step_id, inst_id))
            }
            "latch:create-conversation" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let title = first.get("title").and_then(Value::as_str).unwrap_or("");
                let folder = first.get("folder").and_then(Value::as_str).unwrap_or("");
                match mgr.create_conversation(inst_id, title, folder) {
                    Ok(v) => DispatchOutcome::ok(id, v),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:rename-conversation" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let conv_id = first
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let title = first.get("title").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(
                    id,
                    json!(mgr.rename_conversation(inst_id, conv_id, title)),
                )
            }
            "latch:delete-conversation" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let conv_id = first
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.delete_conversation(inst_id, conv_id)))
            }
            "latch:pin-conversation" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let conv_id = first
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let pinned = first
                    .get("pinned")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                DispatchOutcome::ok(
                    id,
                    mgr.pin_conversation(inst_id, conv_id, pinned)
                        .map(|v| json!(v))
                        .unwrap_or(Value::Null),
                )
            }
            "latch:archive-conversation" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let conv_id = first
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                DispatchOutcome::ok(
                    id,
                    mgr.archive_conversation(inst_id, conv_id)
                        .unwrap_or(Value::Null),
                )
            }
            "latch:list-archived-conversations" => {
                DispatchOutcome::ok(id, Value::Array(mgr.list_archived_conversations()))
            }
            "latch:restore-archived-conversation" => {
                let archive_id = first.get("archiveId").and_then(Value::as_str).unwrap_or("");
                let target_id = first
                    .get("targetInstanceId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let add_folder = first
                    .get("addFolder")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                match mgr.restore_archived_conversation(archive_id, target_id, add_folder) {
                    Ok(v) => DispatchOutcome::ok(id, v),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:delete-archived-conversation" => {
                let archive_id = first.as_str().unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.delete_archived_conversation(archive_id)))
            }
            "latch:bulk-archive-conversations" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let mut count = 0usize;
                if let Some(arr) = first.get("convIds").and_then(Value::as_array) {
                    for cid in arr.iter().filter_map(Value::as_str) {
                        if mgr.archive_conversation(inst_id, cid).is_some() {
                            count += 1;
                        }
                    }
                }
                DispatchOutcome::ok(id, json!({ "archived": count }))
            }
            "latch:bulk-delete-conversations" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let mut del_convs = 0usize;
                let mut del_cps = 0usize;
                if let Some(arr) = first.get("convIds").and_then(Value::as_array) {
                    for cid in arr.iter().filter_map(Value::as_str) {
                        if mgr.delete_conversation(inst_id, cid) {
                            del_convs += 1;
                        }
                    }
                }
                if let Some(arr) = first.get("checkpointRefs").and_then(Value::as_array) {
                    for r in arr {
                        let fp = r.get("folderPath").and_then(Value::as_str).unwrap_or("");
                        let cid = r.get("checkpointId").and_then(Value::as_str).unwrap_or("");
                        if !cid.is_empty() && mgr.delete_checkpoint(inst_id, fp, cid) {
                            del_cps += 1;
                        }
                    }
                }
                DispatchOutcome::ok(
                    id,
                    json!({ "deletedConversations": del_convs, "deletedCheckpoints": del_cps }),
                )
            }
            "latch:bulk-restore-archived" => {
                let target_id = first
                    .get("targetInstanceId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let add_folder = first
                    .get("addFolder")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let mut restored = 0usize;
                if let Some(arr) = first.get("archiveIds").and_then(Value::as_array) {
                    for aid in arr.iter().filter_map(Value::as_str) {
                        if mgr
                            .restore_archived_conversation(aid, target_id, add_folder)
                            .is_ok()
                        {
                            restored += 1;
                        }
                    }
                }
                DispatchOutcome::ok(id, json!({ "restored": restored }))
            }
            "latch:bulk-delete-archived" => {
                let mut deleted = 0usize;
                if let Some(arr) = first.as_array() {
                    for aid in arr.iter().filter_map(Value::as_str) {
                        if mgr.delete_archived_conversation(aid) {
                            deleted += 1;
                        }
                    }
                }
                DispatchOutcome::ok(id, json!({ "deleted": deleted }))
            }
            "latch:get-checkpoint-detail" => {
                let fp = first.get("folderPath").and_then(Value::as_str).unwrap_or("");
                let cid = first
                    .get("checkpointId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                DispatchOutcome::ok(
                    id,
                    mgr.get_checkpoint_detail(fp, cid).unwrap_or(Value::Null),
                )
            }
            "latch:save-conversation-context" => match mgr.save_conversation_context(&first) {
                Ok(v) => DispatchOutcome::ok(id, v),
                Err(e) => DispatchOutcome::err(id, e),
            },
            "latch:delete-checkpoint" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let fp = first.get("folderPath").and_then(Value::as_str).unwrap_or("");
                let cid = first
                    .get("checkpointId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.delete_checkpoint(inst_id, fp, cid)))
            }
            "latch:reset-context-meter" => {
                let (inst_id, conv_id) = if let Some(s) = first.as_str() {
                    (s, "")
                } else {
                    (
                        first.get("id").and_then(Value::as_str).unwrap_or(""),
                        first
                            .get("conversationId")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    )
                };
                DispatchOutcome::ok(id, json!(mgr.reset_context_meter(inst_id, conv_id)))
            }
            "latch:regenerate-auth-token" => {
                let inst_id = first.as_str().unwrap_or("");
                match mgr.regenerate_auth_token(inst_id) {
                    Ok(v) => DispatchOutcome::ok(id, v),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:get-rotation-reminder" => {
                DispatchOutcome::ok(id, mgr.get_rotation_reminder_status())
            }
            "latch:snooze-rotation-reminder" => {
                let disable = first.as_bool().unwrap_or(false);
                DispatchOutcome::ok(id, mgr.snooze_rotation_reminder(disable))
            }
            "latch:perform-rotation" => {
                DispatchOutcome::ok(id, mgr.perform_scheduled_rotation(&first).await)
            }
            "latch:rotate-tailscale-hostname" => {
                let custom = first.as_str().unwrap_or("");
                DispatchOutcome::ok(id, mgr.rotate_tailscale_hostname(custom).await)
            }
            "latch:rotate-tailscale-path" => {
                let (inst_id, custom_path) = if first.is_object() {
                    (
                        first
                            .get("instanceId")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        first.get("path").and_then(Value::as_str).unwrap_or(""),
                    )
                } else {
                    (
                        first.as_str().unwrap_or(""),
                        req.args.get(1).and_then(Value::as_str).unwrap_or(""),
                    )
                };
                let id_opt = if inst_id.trim().is_empty() {
                    None
                } else {
                    Some(inst_id)
                };
                let res = mgr.rotate_tailscale_path(id_opt, custom_path).await;
                if res.get("ok").and_then(Value::as_bool) == Some(true) {
                    DispatchOutcome::ok(id, res)
                } else {
                    let err = res
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("Failed to rotate Tailscale URL path.");
                    DispatchOutcome::err(id, err)
                }
            }
            "latch:get-workspace-intel" => {
                let mgr_bg = mgr.clone();
                let arg = first.clone();
                let res = tokio::task::spawn_blocking(move || mgr_bg.get_workspace_intel(&arg))
                    .await
                    .unwrap_or_else(|_| json!({ "folder": "", "folders": [], "git": null, "rules": [], "skills": [] }));
                DispatchOutcome::ok(id, res)
            }
            "latch:save-rule-file" => {
                let fp = first.get("folderPath").and_then(Value::as_str).unwrap_or("");
                let file_name = first.get("fileName").and_then(Value::as_str).unwrap_or("");
                let content = first.get("content").and_then(Value::as_str).unwrap_or("");
                match mgr.save_rule_file(fp, file_name, content) {
                    Ok(v) => DispatchOutcome::ok(id, v),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:read-skill-detail" => {
                let fp = first.get("folderPath").cloned().unwrap_or(Value::Null);
                let skill_id = first.get("skillId").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(
                    id,
                    mgr.read_skill_detail(&fp, skill_id).unwrap_or(Value::Null),
                )
            }
            "latch:save-instance-instruction" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let item = first.get("item").cloned().unwrap_or(Value::Null);
                match mgr.save_instance_instruction(inst_id, &item) {
                    Ok(v) => DispatchOutcome::ok(id, v),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:toggle-instance-instruction" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let iid = first
                    .get("instructionId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let enabled = first
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                DispatchOutcome::ok(
                    id,
                    json!(mgr.toggle_instance_instruction(inst_id, iid, enabled)),
                )
            }
            "latch:delete-instance-instruction" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let iid = first
                    .get("instructionId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.delete_instance_instruction(inst_id, iid)))
            }
            "latch:bulk-set-intel-enabled" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(id, mgr.bulk_set_intel_enabled(inst_id, &first))
            }
            "latch:bulk-delete-instructions" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let ids: Vec<String> = first
                    .get("instructionIds")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                DispatchOutcome::ok(id, mgr.bulk_delete_instructions(inst_id, &ids))
            }
            "latch:stop-command" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let cmd_id = first.get("cmdId").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(id, json!(mgr.stop_command(inst_id, cmd_id)))
            }
            "latch:clear-exited-commands" => {
                let (inst_id, folder) = if let Some(s) = first.as_str() {
                    (s, "")
                } else {
                    (
                        first.get("id").and_then(Value::as_str).unwrap_or(""),
                        first.get("folder").and_then(Value::as_str).unwrap_or(""),
                    )
                };
                DispatchOutcome::ok(id, json!(mgr.clear_exited_commands(inst_id, folder)))
            }
            "latch:get-command-output" => {
                let inst_id = first.get("id").and_then(Value::as_str).unwrap_or("");
                let cmd_id = first.get("cmdId").and_then(Value::as_str).unwrap_or("");
                DispatchOutcome::ok(
                    id,
                    mgr.get_command_output(inst_id, cmd_id)
                        .unwrap_or(Value::Null),
                )
            }
            "latch:get-notifier-status" => {
                if let Some(n) = mgr.get_notifier() {
                    DispatchOutcome::ok(id, n.status_json())
                } else {
                    let s = mgr.get_settings_struct();
                    DispatchOutcome::ok(
                        id,
                        json!({
                            "running": false,
                            "port": 3789,
                            "enabled": s.desktop_notifications_enabled,
                            "soundEnabled": s.desktop_notification_sound,
                            "preset": s.desktop_notification_preset,
                            "donePreset": s.desktop_notification_done_preset,
                            "volume": s.desktop_notification_volume,
                            "runtime": "rust-axum-gpui"
                        }),
                    )
                }
            }
            "latch:test-desktop-toast" => {
                if let Some(n) = mgr.get_notifier() {
                    let s = mgr.get_settings_struct();
                    let mut req: NotifyRequest =
                        serde_json::from_value(first.clone()).unwrap_or_default();
                    let is_done = req.kind.as_deref() == Some("done");
                    let brand = if s.brand_title.trim().is_empty() {
                        "Latch".to_string()
                    } else {
                        s.brand_title
                    };
                    req.force = Some(true);
                    req.focus_main_window = Some(true);
                    if req.platform.is_none() {
                        req.platform = Some(brand.clone());
                    }
                    if req.cta_text.is_none() {
                        req.cta_text = Some(format!("Click to focus {brand}"));
                    }
                    if req.badge.is_none() {
                        req.badge = Some(if is_done { "DONE" } else { "APPROVAL" }.to_string());
                    }
                    if req.title.is_none() {
                        req.title = Some(
                            if is_done {
                                "Response Finished Preview"
                            } else {
                                "Approval Needed Preview"
                            }
                            .to_string(),
                        );
                    }
                    if req.message.is_none() {
                        req.message = Some(
                            if is_done {
                                "This is how your Response Finished toast and sound will pop up when Gemini, Claude, or ChatGPT completes a turn."
                            } else {
                                "This is how your Approval toast and sound will pop up for Gemini, Claude, ChatGPT, and internal Latch prompts."
                            }
                            .to_string(),
                        );
                    }
                    let event_id = req
                        .event_id
                        .as_deref()
                        .unwrap_or("")
                        .chars()
                        .take(128)
                        .collect::<String>();
                    let mut result = n.notify(req);
                    let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    if ok && n.has_ui() {
                        let toast_id = result
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let rendered = n.wait_for_rendered(&toast_id, &event_id).await;
                        if let Some(obj) = result.as_object_mut() {
                            obj.insert("rendered".to_string(), json!(rendered.rendered));
                            if let Some(ss) = rendered.sound_status.clone() {
                                obj.insert("soundStatus".to_string(), json!(ss));
                            }
                            if let Some(err) = rendered.error.clone() {
                                obj.insert("error".to_string(), json!(err));
                            }
                            obj.insert("ok".to_string(), json!(rendered.rendered));
                        }
                        if !rendered.rendered {
                            let reason = rendered
                                .error
                                .unwrap_or_else(|| "renderer-failed".to_string());
                            return DispatchOutcome::err(
                                id,
                                format!("Desktop toast failed to render: {reason}"),
                            );
                        }
                    }
                    DispatchOutcome::ok(id, result)
                } else {
                    DispatchOutcome::err(id, "Desktop notifier is not initialized")
                }
            }
            "latch:get-lan-status" => {
                if let Some(lan) = &self.lan {
                    DispatchOutcome::ok(id, lan.get_status())
                } else {
                    let s = mgr.get_settings_struct();
                    DispatchOutcome::ok(
                        id,
                        json!({
                            "running": false,
                            "enabled": s.lan_control_enabled,
                            "port": s.lan_control_port,
                            "hasPassword": !s.lan_control_password_hash.is_empty(),
                            "urls": [],
                            "tailscaleUrls": [],
                            "activeSessions": 0
                        }),
                    )
                }
            }
            "latch:set-lan-password" => {
                let pwd = first.as_str().unwrap_or("");
                match mgr.set_lan_password(pwd) {
                    Ok(settings) => {
                        let status = if let Some(lan) = &self.lan {
                            lan.sync_from_settings().await
                        } else {
                            Value::Null
                        };
                        DispatchOutcome::ok(
                            id,
                            json!({ "ok": true, "settings": settings, "status": status }),
                        )
                    }
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:revoke-lan-sessions" => {
                let (revoked, status) = if let Some(lan) = &self.lan {
                    let count = lan.revoke_all_sessions();
                    (count, lan.get_status())
                } else {
                    (0, Value::Null)
                };
                DispatchOutcome::ok(
                    id,
                    json!({ "ok": true, "revoked": revoked, "status": status }),
                )
            }
            "latch:system-power" => {
                let action = first
                    .as_str()
                    .or_else(|| first.get("action").and_then(Value::as_str))
                    .unwrap_or("");
                match execute_system_power_action(mgr.rt_handle(), action, 800).await {
                    Ok(v) => DispatchOutcome::ok(id, v),
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:get-chrome-extension-info" | "latch:sync-chrome-extension" => {
                let info = get_chrome_extension_info(
                    mgr.latch_home(),
                    self.ext_source_dir.as_deref(),
                    true,
                );
                DispatchOutcome::ok(id, info)
            }
            "latch:open-browser-extensions" => {
                let browser_id = first.as_str().filter(|s| !s.trim().is_empty());
                let res = open_browser_extensions_page(
                    mgr.latch_home(),
                    self.ext_source_dir.as_deref(),
                    browser_id,
                );
                DispatchOutcome::ok(id, res)
            }
            "latch:check-tailscale" => DispatchOutcome::ok(id, mgr.get_tailscale_status().await),
            "latch:test-external-mcp" => {
                let res = latch_mcp::mcp_hub::test_external_mcp_config(&first, mgr.latch_home()).await;
                DispatchOutcome::ok(id, res)
            }
            "latch:authorize-external-mcp" => {
                let mut patched = first.clone();
                if let Some(obj) = patched.as_object_mut() {
                    obj.insert("transport".to_string(), json!("http"));
                    obj.insert("authType".to_string(), json!("oauth"));
                    obj.insert("enabled".to_string(), json!(true));
                }
                let list = latch_mcp::mcp_hub::sanitize_external_mcps(&Value::Array(vec![patched]));
                let Some(cfg) = list.into_iter().next().filter(|c| !c.url.is_empty()) else {
                    return DispatchOutcome::err(
                        id,
                        "A valid HTTP/HTTPS MCP Server URL is required for OAuth sign-in.",
                    );
                };
                match latch_mcp::mcp_oauth::authorize_oauth_mcp(
                    &cfg.url,
                    &cfg.oauth_client_id,
                    &cfg.oauth_client_secret,
                    &cfg.oauth_scope,
                    Some(mgr.latch_home()),
                    180_000,
                    |auth_url| async move {
                        open_path_os(&auth_url)
                            .map_err(|e| format!("Failed opening browser for OAuth sign-in: {e}"))
                    },
                )
                .await
                {
                    Ok(res) => {
                        mgr.broadcast_reset_external_mcp_auth(&cfg.url);
                        let status =
                            latch_mcp::mcp_oauth::get_oauth_status(&cfg.url, Some(mgr.latch_home()));
                        let mut v = serde_json::to_value(res).unwrap_or_else(|_| json!({ "ok": true }));
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert(
                                "oauthStatus".to_string(),
                                serde_json::to_value(status).unwrap_or(Value::Null),
                            );
                        }
                        DispatchOutcome::ok(id, v)
                    }
                    Err(e) => DispatchOutcome::err(id, e),
                }
            }
            "latch:disconnect-external-mcp-oauth" => {
                let clean_url = first.as_str().unwrap_or_default().trim();
                let removed =
                    latch_mcp::mcp_oauth::delete_oauth_record(clean_url, Some(mgr.latch_home()));
                mgr.broadcast_reset_external_mcp_auth(clean_url);
                let status =
                    latch_mcp::mcp_oauth::get_oauth_status(clean_url, Some(mgr.latch_home()));
                DispatchOutcome::ok(
                    id,
                    json!({
                        "ok": true,
                        "removed": removed,
                        "oauthStatus": status,
                    }),
                )
            }
            "latch:get-external-mcp-oauth-status" => {
                let clean_url = first.as_str().unwrap_or_default().trim();
                let status =
                    latch_mcp::mcp_oauth::get_oauth_status(clean_url, Some(mgr.latch_home()));
                DispatchOutcome::ok(id, serde_json::to_value(status).unwrap_or_else(|_| json!({ "authorized": false })))
            }
            "latch:get-external-mcp-oauth-statuses" => {
                let urls: Vec<String> = first
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let statuses =
                    latch_mcp::mcp_oauth::get_oauth_statuses(&urls, Some(mgr.latch_home()));
                DispatchOutcome::ok(id, serde_json::to_value(statuses).unwrap_or_else(|_| json!({})))
            }
            "latch:copy-text" => {
                let text = first.as_str().unwrap_or_default().to_string();
                match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text)) {
                    Ok(()) => DispatchOutcome::ok(id, json!(true)),
                    Err(e) => DispatchOutcome::err(id, format!("Clipboard error: {e}")),
                }
            }
            "latch:open-folder" => {
                if let Some(target) = first.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if Path::new(target).is_dir() {
                        let _ = open_path_os(target);
                    } else {
                        return DispatchOutcome::err(id, "Target path is not a directory.");
                    }
                }
                DispatchOutcome::ok(id, json!(true))
            }
            "latch:open-external" => {
                if let Some(raw) = first.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Ok(parsed) = url::Url::parse(raw) {
                        if matches!(parsed.scheme(), "https" | "http") {
                            let _ = open_path_os(parsed.as_str());
                        }
                    }
                }
                DispatchOutcome::ok(id, json!(true))
            }
            "latch:open-terminal" => {
                if let Some(dir) = first.as_str().filter(|s| Path::new(s).is_dir()) {
                    #[cfg(target_os = "windows")]
                    {
                        use std::os::windows::process::CommandExt;
                        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
                        let _ = Command::new("powershell.exe")
                            .arg("-NoExit")
                            .current_dir(dir)
                            .creation_flags(CREATE_NEW_CONSOLE)
                            .spawn();
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let _ = Command::new("open").args(["-a", "Terminal", dir]).spawn();
                    }
                    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
                    {
                        let _ = Command::new("x-terminal-emulator").current_dir(dir).spawn();
                    }
                }
                DispatchOutcome::ok(id, json!(true))
            }
            "latch:open-vscode" => {
                if let Some(target) = first.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if Path::new(target).exists() {
                        #[cfg(target_os = "windows")]
                        {
                            let launched = find_vscode_exe().and_then(|exe| {
                                Command::new(exe).arg(target).spawn().ok()
                            });
                            if launched.is_none() && is_safe_win_cmd_arg(target) {
                                use std::os::windows::process::CommandExt;
                                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                                let _ = Command::new("cmd.exe")
                                    .args(["/c", "code.cmd", target])
                                    .creation_flags(CREATE_NO_WINDOW)
                                    .spawn();
                            }
                        }
                        #[cfg(not(target_os = "windows"))]
                        {
                            let _ = Command::new("code").arg(target).spawn();
                        }
                    }
                }
                DispatchOutcome::ok(id, json!(true))
            }
            other => DispatchOutcome::err(id, format!("Unknown IPC channel: {other}")),
        }
    }
}

#[cfg(target_os = "windows")]
fn find_vscode_exe() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Programs\Microsoft VS Code\Code.exe"));
    }
    if let Ok(pf) = std::env::var("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join(r"Microsoft VS Code\Code.exe"));
    }
    if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
        candidates.push(PathBuf::from(pf86).join(r"Microsoft VS Code\Code.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(target_os = "windows")]
fn is_safe_win_cmd_arg(s: &str) -> bool {
    !s.is_empty()
        && !s
            .chars()
            .any(|c| matches!(c, '&' | '|' | '<' | '>' | '^' | '%' | '!' | '"' | '\r' | '\n' | '\0'))
}

fn open_path_os(target: &str) -> std::io::Result<()> {
    if target.contains('\0') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Target contains NUL byte",
        ));
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let op: Vec<u16> = OsStr::new("open")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let file: Vec<u16> = OsStr::new(target)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (rc as isize) <= 32 {
            return Err(std::io::Error::other(format!(
                "ShellExecuteW failed with code {}",
                rc as isize
            )));
        }
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(target).spawn()?;
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(target).spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::generate_auth_token;

    #[tokio::test]
    async fn dispatcher_persists_settings_and_manages_instances() {
        let tmp = std::env::temp_dir().join(format!("vb-disp-test-{}", generate_auth_token()));
        let home = tmp.join("home");
        let proj = tmp.join("proj");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();

        let mgr = InstanceManager::new(
            tokio::runtime::Handle::current(),
            Some(home.clone()),
            None,
            String::new(),
            None,
        );
        let core = CoreState::new(mgr, None, None);

        let r1 = core
            .dispatch_async(LatchInvokeRequest {
                id: 1,
                channel: "latch:update-settings".to_string(),
                args: vec![json!({ "patch": { "theme": "light", "uiScale": 110, "brandTitle": "MyLatch", "minimizeToTray": true } })],
            })
            .await;
        assert!(r1.response.ok);
        assert!(matches!(
            r1.action,
            CoreAction::SettingsUpdated {
                ref theme,
                theme_changed: true,
                ref brand_title,
                minimize_to_tray: true,
            } if theme == "light" && brand_title == "MyLatch"
        ));
        assert!(home.join("gui-settings.json").is_file());

        let r2 = core
            .dispatch_async(LatchInvokeRequest {
                id: 2,
                channel: "latch:add-instance".to_string(),
                args: vec![json!({
                    "projectDir": proj.to_string_lossy(),
                    "name": "Demo",
                    "autoStart": false
                })],
            })
            .await;
        assert!(r2.response.ok);
        assert_eq!(r2.response.result.as_ref().unwrap()["name"], "Demo");

        let r3 = core
            .dispatch_async(LatchInvokeRequest {
                id: 3,
                channel: "latch:list".to_string(),
                args: vec![],
            })
            .await;
        assert_eq!(r3.response.result.as_ref().unwrap().as_array().unwrap().len(), 1);

        let r4 = core
            .dispatch_async(LatchInvokeRequest {
                id: 4,
                channel: "latch:get-chrome-extension-info".to_string(),
                args: vec![],
            })
            .await;
        assert!(r4.response.ok);
        assert_eq!(r4.response.result.as_ref().unwrap()["synced"], true);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
