pub mod models;
pub mod persistence;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::Context;
use latch_core::CoreEvent;
use latch_protocol::AppSettings;
use serde_json::Value;

use crate::state::models::{ArchivedConversation, InstanceView, LogEntry, WorkspaceIntel};
use crate::state::persistence::UiLayoutPrefs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceTab {
    Conversations,
    Intel,
    Commands,
    Logs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFilter {
    All,
    Server,
    Tunnel,
    Errors,
}

impl LogFilter {
    pub fn matches(&self, entry: &LogEntry) -> bool {
        match self {
            LogFilter::All => true,
            LogFilter::Server => entry.source.eq_ignore_ascii_case("server"),
            LogFilter::Tunnel => entry.source.eq_ignore_ascii_case("tunnel"),
            LogFilter::Errors => {
                entry.level.eq_ignore_ascii_case("error")
                    || entry.level.eq_ignore_ascii_case("warn")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightSubTab {
    Markdown,
    Changes,
    Plan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum RightPreviewKind {
    Conversation,
    Checkpoint,
    Instruction,
    Rule,
    Skill,
    Archive,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct RightPreviewState {
    pub kind: RightPreviewKind,
    pub id: String,
    pub inst_id: String,
    pub title: String,
    pub folder: String,
    pub meta_line: String,
    pub badge_primary: String,
    pub badge_secondary: String,
    pub has_saved_file: bool,
    pub markdown: String,
    pub sub_tab: RightSubTab,
    pub editing: bool,
    pub draft: String,
    /// Monotonic counter incremented when the editor needs to be hydrated with `draft`.
    pub editor_sync_rev: u64,
    pub extra_path: String,
    pub enabled_flag: bool,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub enum OpenPopup {
    InstanceMenu {
        inst_id: String,
        x: f32,
        y: f32,
    },
    HeaderOverflow,
    FolderContext {
        inst_id: String,
        folder: String,
        x: f32,
        y: f32,
    },
    ApprovalModeMenu,
    TunnelProviderMenu,
    ConversationMenu {
        inst_id: String,
        conv_id: String,
    },
    ArchiveBulkTargetMenu,
    ArchiveCardTargetMenu {
        archive_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ConfirmAction {
    BulkDeleteConversations {
        inst_id: String,
        conv_ids: Vec<String>,
    },
    DeleteConversation {
        inst_id: String,
        conv_id: String,
        title: String,
    },
    DeleteCheckpoint {
        inst_id: String,
        folder: String,
        checkpoint_id: String,
    },
    ClearFileHistory {
        inst_id: String,
    },
    RollbackConversation {
        inst_id: String,
        conv_id: String,
        to_step_index: u64,
        title: String,
    },
    DeleteArchived {
        archive_id: String,
        title: String,
    },
    BulkDeleteInstructions {
        inst_id: String,
        instruction_ids: Vec<String>,
    },
    BulkDeleteArchived {
        archive_ids: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ActiveModal {
    CreateInstance,
    RenameInstance { inst_id: String },
    DeleteInstance { inst_id: String },
    NewConversation { inst_id: String, folder: String },
    RenameConversation { inst_id: String, conv_id: String },
    InstanceInstruction { inst_id: String, instr_id: Option<String>, folder: String },
    RuleEditor { folder: String, file_name: String },
    Settings { tab: String },
    ExternalMcps,
    TailscaleGuide,
    ChromeExtGuide,
    CommandLog { inst_id: String, cmd_id: String },
    LinkRegenerated,
    RotationReminder,
    Confirm {
        title: String,
        message: String,
        confirm_label: String,
        action: ConfirmAction,
    },
}

#[derive(Debug, Clone)]
pub struct InAppToast {
    pub id: u64,
    pub message: String,
    pub kind: ToastKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Error,
}

#[allow(dead_code)]
pub struct AppStore {
    pub latch_home: PathBuf,
    pub layout: UiLayoutPrefs,
    pub settings: AppSettings,
    pub resolved_is_dark: bool,

    pub instances: Vec<InstanceView>,
    pub selected_instance_id: Option<String>,
    pub folder_filter: String,
    pub collapsed_instances: HashSet<String>,

    pub show_archive_view: bool,
    pub active_tab: WorkspaceTab,
    pub conn_expanded: bool,
    pub conn_anim_rev: u64,
    pub conn_animating: bool,
    pub left_anim_rev: u64,
    pub left_animating: bool,
    pub right_anim_rev: u64,
    pub right_animating: bool,
    pub show_endpoint_token: bool,
    pub show_auth_token: bool,
    pub copied_url_flash: bool,

    // Phase 4: Conversations & Context tab state
    pub conv_search: String,
    pub conv_select_mode: bool,
    pub selected_convs: HashSet<String>,
    pub dismissed_empty_notice: bool,
    pub show_file_activity: bool,
    pub file_activity_anim_rev: u64,
    pub file_activity_animating: bool,
    pub copied_resume_conv_id: Option<String>,

    // Phase 5: Right Docked Preview Panel diff state
    pub expanded_diff_steps: HashSet<String>,
    pub step_diff_cache: HashMap<String, String>,
    pub step_diff_loading: HashSet<String>,
    pub next_editor_sync_rev: u64,

    // Phase 6: Intel, Commands, Logs & Archive state
    pub intel_select_mode: bool,
    pub selected_instructions: HashSet<String>,
    pub selected_rules: HashSet<String>,
    pub selected_skills: HashSet<String>,
    pub cmd_full_output_cache: HashMap<String, String>,
    pub log_filter: LogFilter,
    pub logs_auto_scroll: bool,
    pub logs_version: u64,
    pub archive_search: String,
    pub archive_select_mode: bool,
    pub selected_archived: HashSet<String>,
    pub archive_bulk_target_id: Option<String>,
    pub archive_card_targets: HashMap<String, String>,
    pub archive_card_add_folder: HashMap<String, bool>,

    pub open_popup: Option<OpenPopup>,
    pub active_modal: Option<ActiveModal>,
    pub modal_open_rev: u64,

    pub archived: Vec<ArchivedConversation>,
    pub intel_cache: WorkspaceIntel,
    pub right_preview: Option<RightPreviewState>,

    pub global_status: String,
    pub next_toast_id: u64,
    pub in_app_toasts: Vec<InAppToast>,
    pub last_link_regen: Option<Value>,
    pub booted: bool,
}

impl AppStore {
    pub fn new(
        latch_home: PathBuf,
        settings: AppSettings,
        initial_instances: Vec<Value>,
        initial_archived: Vec<Value>,
        resolved_is_dark: bool,
    ) -> Self {
        let layout = UiLayoutPrefs::load(&latch_home);
        let instances: Vec<InstanceView> = initial_instances
            .into_iter()
            .filter_map(InstanceView::from_value)
            .collect();
        let archived: Vec<ArchivedConversation> = initial_archived
            .into_iter()
            .filter_map(ArchivedConversation::from_value)
            .collect();
        let selected_instance_id = instances.first().map(|i| i.id.clone());

        Self {
            latch_home,
            layout,
            settings,
            resolved_is_dark,
            instances,
            selected_instance_id,
            folder_filter: "all".to_string(),
            collapsed_instances: HashSet::new(),
            show_archive_view: false,
            active_tab: WorkspaceTab::Conversations,
            conn_expanded: false,
            conn_anim_rev: 0,
            conn_animating: false,
            left_anim_rev: 0,
            left_animating: false,
            right_anim_rev: 0,
            right_animating: false,
            show_endpoint_token: false,
            show_auth_token: false,
            copied_url_flash: false,
            conv_search: String::new(),
            conv_select_mode: false,
            selected_convs: HashSet::new(),
            dismissed_empty_notice: false,
            show_file_activity: false,
            file_activity_anim_rev: 0,
            file_activity_animating: false,
            copied_resume_conv_id: None,
            expanded_diff_steps: HashSet::new(),
            step_diff_cache: HashMap::new(),
            step_diff_loading: HashSet::new(),
            next_editor_sync_rev: 1,
            intel_select_mode: false,
            selected_instructions: HashSet::new(),
            selected_rules: HashSet::new(),
            selected_skills: HashSet::new(),
            cmd_full_output_cache: HashMap::new(),
            log_filter: LogFilter::All,
            logs_auto_scroll: true,
            logs_version: 0,
            archive_search: String::new(),
            archive_select_mode: false,
            selected_archived: HashSet::new(),
            archive_bulk_target_id: None,
            archive_card_targets: HashMap::new(),
            archive_card_add_folder: HashMap::new(),
            open_popup: None,
            active_modal: None,
            modal_open_rev: 0,
            archived,
            intel_cache: WorkspaceIntel::default(),
            right_preview: None,
            global_status: String::new(),
            next_toast_id: 1,
            in_app_toasts: Vec::new(),
            last_link_regen: None,
            booted: true,
        }
    }

    pub fn selected_instance(&self) -> Option<&InstanceView> {
        let id = self.selected_instance_id.as_deref()?;
        self.instances.iter().find(|i| i.id == id)
    }

    pub fn instance_by_id(&self, id: &str) -> Option<&InstanceView> {
        self.instances.iter().find(|i| i.id == id)
    }

    pub fn viewed_folder_path(&self, inst: &InstanceView) -> String {
        if !self.folder_filter.is_empty() && !self.folder_filter.eq_ignore_ascii_case("all") {
            self.folder_filter.clone()
        } else {
            inst.project_dir.clone()
        }
    }

    pub fn brand_title(&self) -> &str {
        let t = self.settings.brand_title.trim();
        if t.is_empty() {
            "Latch"
        } else {
            t
        }
    }

    pub fn now_unix_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    pub fn bump_editor_sync_rev(&mut self) -> u64 {
        self.next_editor_sync_rev += 1;
        self.next_editor_sync_rev
    }

    pub fn select_instance(&mut self, inst_id: String, cx: &mut Context<Self>) {
        self.show_archive_view = false;
        self.open_popup = None;
        if self.selected_instance_id.as_deref() != Some(inst_id.as_str()) {
            self.selected_instance_id = Some(inst_id);
            self.folder_filter = "all".to_string();
            self.show_endpoint_token = false;
            self.show_auth_token = false;
            self.conv_select_mode = false;
            self.selected_convs.clear();
        }
        cx.notify();
    }

    pub fn select_folder_filter(&mut self, folder: String, cx: &mut Context<Self>) {
        self.folder_filter = if folder.is_empty() {
            "all".to_string()
        } else {
            folder
        };
        self.open_popup = None;
        self.selected_convs.clear();
        cx.notify();
    }

    pub fn set_conv_search(&mut self, query: String, cx: &mut Context<Self>) {
        if self.conv_search != query {
            self.conv_search = query;
            cx.notify();
        }
    }

    pub fn clear_conv_selections(&mut self, exit_mode: bool, cx: &mut Context<Self>) {
        self.selected_convs.clear();
        if exit_mode {
            self.conv_select_mode = false;
        }
        cx.notify();
    }

    pub fn toggle_conv_selected(&mut self, conv_id: &str, cx: &mut Context<Self>) {
        if !self.selected_convs.remove(conv_id) {
            self.selected_convs.insert(conv_id.to_string());
        }
        cx.notify();
    }

    pub fn clear_intel_selections(&mut self, exit_mode: bool, cx: &mut Context<Self>) {
        self.selected_instructions.clear();
        self.selected_rules.clear();
        self.selected_skills.clear();
        if exit_mode {
            self.intel_select_mode = false;
        }
        cx.notify();
    }

    pub fn toggle_instruction_selected(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.selected_instructions.remove(id) {
            self.selected_instructions.insert(id.to_string());
        }
        cx.notify();
    }

    pub fn toggle_rule_selected(&mut self, key_lower: &str, cx: &mut Context<Self>) {
        if !self.selected_rules.remove(key_lower) {
            self.selected_rules.insert(key_lower.to_string());
        }
        cx.notify();
    }

    pub fn toggle_skill_selected(&mut self, key_lower: &str, cx: &mut Context<Self>) {
        if !self.selected_skills.remove(key_lower) {
            self.selected_skills.insert(key_lower.to_string());
        }
        cx.notify();
    }

    pub fn set_archive_search(&mut self, query: String, cx: &mut Context<Self>) {
        if self.archive_search != query {
            self.archive_search = query;
            cx.notify();
        }
    }

    pub fn clear_archive_selections(&mut self, exit_mode: bool, cx: &mut Context<Self>) {
        self.selected_archived.clear();
        if exit_mode {
            self.archive_select_mode = false;
        }
        cx.notify();
    }

    pub fn toggle_archived_selected(&mut self, archive_id: &str, cx: &mut Context<Self>) {
        if !self.selected_archived.remove(archive_id) {
            self.selected_archived.insert(archive_id.to_string());
        }
        cx.notify();
    }

    pub fn default_restore_target_id(&self) -> Option<String> {
        if let Some(sel) = &self.selected_instance_id {
            if self.instances.iter().any(|i| &i.id == sel) {
                return Some(sel.clone());
            }
        }
        self.instances.first().map(|i| i.id.clone())
    }

    pub fn apply_settings_patch(&mut self, val: &Value, cx: &mut Context<Self>) {
        if let Ok(parsed) = serde_json::from_value::<AppSettings>(val.clone()) {
            self.settings = parsed;
            cx.notify();
            return;
        }
        if let Some(arr) = val.get("disabledRules").and_then(Value::as_array) {
            self.settings.disabled_rules = arr
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
        }
        if let Some(arr) = val.get("disabledSkills").and_then(Value::as_array) {
            self.settings.disabled_skills = arr
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
        }
        cx.notify();
    }

    pub fn flash_copied_resume(&mut self, conv_id: String, cx: &mut Context<Self>) {
        self.copied_resume_conv_id = Some(conv_id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.copied_resume_conv_id.as_deref() == Some(conv_id.as_str()) {
                    s.copied_resume_conv_id = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn set_right_preview(&mut self, preview: RightPreviewState, cx: &mut Context<Self>) {
        self.right_preview = Some(preview);
        if !self.layout.right_open {
            self.set_right_sidebar_open(true, cx);
        } else {
            cx.notify();
        }
    }

    pub fn start_context_editing(&mut self, initial_draft: String, cx: &mut Context<Self>) {
        let rev = self.bump_editor_sync_rev();
        if let Some(p) = self.right_preview.as_mut() {
            p.sub_tab = RightSubTab::Markdown;
            p.editing = true;
            p.draft = initial_draft;
            p.editor_sync_rev = rev;
        }
        if !self.layout.right_open {
            self.set_right_sidebar_open(true, cx);
        } else {
            cx.notify();
        }
    }

    pub fn cancel_context_editing(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(p) = self.right_preview.as_mut() {
            if p.editing {
                p.editing = false;
                p.draft.clear();
                cx.notify();
                return true;
            }
        }
        false
    }

    pub fn update_context_draft(&mut self, next: String, cx: &mut Context<Self>) {
        if let Some(p) = self.right_preview.as_mut() {
            if p.editing && p.draft != next {
                p.draft = next;
                cx.notify();
            }
        }
    }

    pub fn close_popups(&mut self, cx: &mut Context<Self>) -> bool {
        if self.open_popup.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    pub fn open_modal(&mut self, modal: ActiveModal, cx: &mut Context<Self>) {
        self.open_popup = None;
        self.active_modal = Some(modal);
        self.modal_open_rev = self.modal_open_rev.wrapping_add(1);
        cx.notify();
    }

    pub fn close_modal(&mut self, cx: &mut Context<Self>) -> bool {
        if self.active_modal.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    pub fn push_toast(&mut self, message: impl Into<String>, kind: ToastKind, cx: &mut Context<Self>) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.in_app_toasts.push(InAppToast {
            id,
            message: message.into(),
            kind,
        });
        if self.in_app_toasts.len() > 4 {
            let overflow = self.in_app_toasts.len() - 4;
            self.in_app_toasts.drain(0..overflow);
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2800))
                .await;
            let _ = this.update(cx, |s, cx| {
                s.in_app_toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn flash_copied_url(&mut self, cx: &mut Context<Self>) {
        self.copied_url_flash = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |s, cx| {
                s.copied_url_flash = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_left_sidebar(&mut self, cx: &mut Context<Self>) {
        self.layout.left_open = !self.layout.left_open;
        self.left_anim_rev = self.left_anim_rev.wrapping_add(1);
        self.left_animating = true;
        let rev = self.left_anim_rev;
        self.layout.save(&self.latch_home);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(260))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.left_anim_rev == rev {
                    s.left_animating = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn set_right_sidebar_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.layout.right_open == open {
            return;
        }
        self.layout.right_open = open;
        self.right_anim_rev = self.right_anim_rev.wrapping_add(1);
        self.right_animating = true;
        let rev = self.right_anim_rev;
        self.layout.save(&self.latch_home);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.right_anim_rev == rev {
                    s.right_animating = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn toggle_right_sidebar(&mut self, cx: &mut Context<Self>) {
        let next = !self.layout.right_open;
        self.set_right_sidebar_open(next, cx);
    }

    pub fn set_conn_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        if self.conn_expanded == expanded {
            return;
        }
        self.conn_expanded = expanded;
        self.open_popup = None;
        self.conn_anim_rev = self.conn_anim_rev.wrapping_add(1);
        self.conn_animating = true;
        let rev = self.conn_anim_rev;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.conn_anim_rev == rev {
                    s.conn_animating = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn toggle_file_activity(&mut self, cx: &mut Context<Self>) {
        self.show_file_activity = !self.show_file_activity;
        self.file_activity_anim_rev = self.file_activity_anim_rev.wrapping_add(1);
        self.file_activity_animating = true;
        let rev = self.file_activity_anim_rev;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.file_activity_anim_rev == rev {
                    s.file_activity_animating = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn set_left_width(&mut self, width: f32, persist: bool, cx: &mut Context<Self>) {
        self.layout.left_width = width.clamp(
            persistence::MIN_LEFT_WIDTH,
            persistence::MAX_LEFT_WIDTH,
        );
        if persist {
            self.layout.save(&self.latch_home);
        }
        cx.notify();
    }

    pub fn set_right_width(&mut self, width: f32, persist: bool, cx: &mut Context<Self>) {
        self.layout.right_width = width.clamp(
            persistence::MIN_RIGHT_WIDTH,
            persistence::MAX_RIGHT_WIDTH,
        );
        if persist {
            self.layout.save(&self.latch_home);
        }
        cx.notify();
    }

    pub fn persist_layout(&self) {
        self.layout.save(&self.latch_home);
    }

    pub fn apply_core_event(&mut self, evt: CoreEvent, cx: &mut Context<Self>) {
        match evt {
            CoreEvent::InstanceUpdated(val) => {
                if let Some(updated) = InstanceView::from_value(val) {
                    let prefix = format!("{}::", updated.id);
                    let valid_cmds: HashSet<&str> =
                        updated.commands.iter().map(|c| c.id.as_str()).collect();
                    self.cmd_full_output_cache.retain(|k, _| {
                        match k.strip_prefix(&prefix) {
                            Some(cmd_id) => valid_cmds.contains(cmd_id),
                            None => true,
                        }
                    });
                    // Clean up selected_convs that no longer exist if this is the selected instance.
                    let is_selected =
                        self.selected_instance_id.as_deref() == Some(updated.id.as_str());
                    if is_selected {
                        let valid: HashSet<&str> =
                            updated.conversations.iter().map(|c| c.id.as_str()).collect();
                        self.selected_convs.retain(|cid| valid.contains(cid.as_str()));
                    }
                    let logs_len_changed =
                        if let Some(slot) = self.instances.iter_mut().find(|i| i.id == updated.id) {
                            let changed = slot.logs.len() != updated.logs.len();
                            *slot = updated;
                            changed
                        } else {
                            let new_id = updated.id.clone();
                            let changed = !updated.logs.is_empty();
                            self.instances.push(updated);
                            if self.selected_instance_id.is_none() {
                                self.selected_instance_id = Some(new_id);
                            }
                            changed
                        };
                    if is_selected && logs_len_changed {
                        self.logs_version = self.logs_version.wrapping_add(1);
                    }
                    cx.notify();
                }
            }
            CoreEvent::InstanceLog { instance_id, entry } => {
                let is_selected = self.selected_instance_id.as_deref() == Some(instance_id.as_str());
                if let Some(inst) = self.instances.iter_mut().find(|i| i.id == instance_id) {
                    if let Ok(parsed) = serde_json::from_value::<LogEntry>(entry) {
                        inst.logs.push(parsed);
                        let cap = (self.settings.max_log_lines.max(50)) as usize;
                        if inst.logs.len() > cap {
                            let drop_n = inst.logs.len() - cap;
                            inst.logs.drain(0..drop_n);
                        }
                        if is_selected {
                            self.logs_version = self.logs_version.wrapping_add(1);
                        }
                        cx.notify();
                    }
                }
            }
            CoreEvent::CommandOutput {
                instance_id,
                cmd_id,
                chunk,
                output_length,
            } => {
                if let Some(inst) = self.instances.iter_mut().find(|i| i.id == instance_id) {
                    if let Some(cmd) = inst.commands.iter_mut().find(|c| c.id == cmd_id) {
                        cmd.output.push_str(&chunk);
                        cmd.output_length = output_length;
                        let key = format!("{instance_id}::{cmd_id}");
                        if let Some(cached) = self.cmd_full_output_cache.get_mut(&key) {
                            cached.push_str(&chunk);
                        }
                        if cmd.output.len() > 8192 {
                            let start = cmd.output.len() - 8192;
                            let safe = cmd
                                .output
                                .char_indices()
                                .find(|(idx, _)| *idx >= start)
                                .map(|(idx, _)| idx)
                                .unwrap_or(0);
                            cmd.output = cmd.output[safe..].to_string();
                            cmd.output_truncated = true;
                        }
                        cx.notify();
                    }
                }
            }
            CoreEvent::InstanceDeleted(id) => {
                self.instances.retain(|i| i.id != id);
                if self.selected_instance_id.as_deref() == Some(id.as_str()) {
                    self.selected_instance_id = self.instances.first().map(|i| i.id.clone());
                    self.folder_filter = "all".to_string();
                    self.selected_convs.clear();
                    self.conv_select_mode = false;
                }
                cx.notify();
            }
            CoreEvent::ArchiveUpdated(items) => {
                self.archived = items
                    .into_iter()
                    .filter_map(ArchivedConversation::from_value)
                    .collect();
                let valid: HashSet<&str> = self.archived.iter().map(|a| a.id.as_str()).collect();
                self.selected_archived.retain(|id| valid.contains(id.as_str()));
                cx.notify();
            }
            CoreEvent::LinkRegenerated(payload) => {
                self.last_link_regen = Some(payload);
                if self.settings.notify_link_regen {
                    self.open_modal(ActiveModal::LinkRegenerated, cx);
                } else {
                    cx.notify();
                }
            }
            CoreEvent::GlobalStatus(msg) => {
                self.global_status = msg;
                cx.notify();
            }
            CoreEvent::FocusInstance { instance_id, .. } => {
                if self.instances.iter().any(|i| i.id == instance_id) {
                    self.selected_instance_id = Some(instance_id);
                    self.show_archive_view = false;
                    self.active_tab = WorkspaceTab::Conversations;
                    cx.notify();
                }
            }
        }
    }
}
