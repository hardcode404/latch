pub mod cmd_log_modal;
pub mod confirm_modal;
pub mod conv_modal;
pub mod external_mcps;
pub mod guides;
pub mod instance_modals;
pub mod instruction_modal;
pub mod rule_editor_modal;
pub mod security_modals;
pub mod settings;
pub mod ui;

use std::time::Duration;

use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::{
    deferred, div, ease_out_quint, px, Animation, AnimationExt as _, AppContext, Context, Entity,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, SharedString, Styled,
    Window,
};
use latch_protocol::AppSettings;

use crate::modals::cmd_log_modal::render_command_log_modal;
use crate::modals::confirm_modal::render_confirm_modal;
use crate::modals::conv_modal::render_conv_modal;
use crate::modals::external_mcps::{
    refresh_ext_oauth_statuses, render_external_mcps_modal, ExternalMcpsState,
};
use crate::modals::guides::{
    fetch_chrome_ext_guide, fetch_tailscale_status, render_chrome_ext_guide_modal,
    render_tailscale_guide_modal, ChromeExtGuideState, TailscaleGuideState,
};
use crate::modals::instance_modals::{
    render_create_instance_modal, render_delete_instance_modal, render_rename_instance_modal,
};
use crate::modals::instruction_modal::render_instruction_modal;
use crate::modals::rule_editor_modal::{find_cached_rule_content, render_rule_editor_modal};
use crate::modals::security_modals::{
    fetch_rotation_reminder, render_link_regenerated_modal, render_rotation_reminder_modal,
    RotationReminderState,
};
use crate::modals::settings::{
    refresh_chrome_ext_info, refresh_lan_status, render_settings_modal, LanStatusView,
    SettingsFormState,
};
use crate::state::{ActiveModal, AppStore};
use crate::theme::LatchPalette;

/// Stateful modal host owning text inputs, dropdown flags, and form drafts across all 13 Latch modals.
pub struct ModalHost {
    store: Entity<AppStore>,
    last_hydrated_rev: u64,
    pub open_dropdown: Option<String>,

    // Create / Rename Instance
    pub create_inst_name_input: Entity<InputState>,
    pub create_inst_folders: Vec<String>,
    pub rename_inst_input: Entity<InputState>,

    // New / Rename Conversation
    pub conv_title_input: Entity<InputState>,
    pub conv_folder: String,

    // Instance System Instruction
    pub instr_title_input: Entity<InputState>,
    pub instr_content_input: Entity<TextareaState>,
    pub instr_folder: String,
    pub instr_enabled: bool,

    // Rule Editor
    pub rule_content_input: Entity<TextareaState>,
    pub rule_folder: String,
    pub rule_file: String,

    // 6-Tab Settings
    pub settings_form: SettingsFormState,

    // External MCPs & LLMs
    pub ext_mcps: ExternalMcpsState,

    // Operational & Guide Modals
    pub ts_guide: TailscaleGuideState,
    pub chrome_guide: ChromeExtGuideState,
    pub rotation_state: RotationReminderState,
}

impl ModalHost {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let create_inst_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Leave blank to use first folder name")
        });
        let rename_inst_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Enter instance name"));
        let conv_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. Checkout Flow & Stripe Webhook")
        });
        let instr_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. Never Auto-Commit / Shader Rules")
        });
        let instr_content_input = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(
                "Write clear instructions injected into the MCP session when this folder is active...",
            )
        });
        let rule_content_input = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(
                "# Project Guidelines\n- Never commit automatically\n- Run tests after edits",
            )
        });

        let settings_form = SettingsFormState {
            active_tab: "branding".to_string(),
            draft: AppSettings::default(),
            apply_mode_existing: false,
            lan_status: LanStatusView::default(),
            chrome_ext_path: String::new(),
            brand_title_input: cx.new(|cx| InputState::new(window, cx).placeholder("Latch")),
            app_instr_input: cx.new(|cx| {
                TextareaState::new(window, cx).placeholder(
                    "e.g. Always keep edits clean and modular. Never git commit unless asked...",
                )
            }),
            ctx_budget_input: cx.new(|cx| InputState::new(window, cx).placeholder("512000")),
            ctx_warn_input: cx.new(|cx| InputState::new(window, cx).placeholder("70")),
            ctx_urgent_input: cx.new(|cx| InputState::new(window, cx).placeholder("90")),
            ctx_idle_input: cx.new(|cx| InputState::new(window, cx).placeholder("60")),
            ctx_img_tokens_input: cx.new(|cx| InputState::new(window, cx).placeholder("1000")),
            list_dir_max_input: cx.new(|cx| InputState::new(window, cx).placeholder("25")),
            extra_skills_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder("Optional extra folders containing SKILL.md files")
            }),
            tailscale_path_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("Auto-detect")),
            base_port_input: cx.new(|cx| InputState::new(window, cx).placeholder("3737")),
            health_interval_input: cx.new(|cx| InputState::new(window, cx).placeholder("30")),
            auto_cp_input: cx.new(|cx| InputState::new(window, cx).placeholder("60")),
            max_logs_input: cx.new(|cx| InputState::new(window, cx).placeholder("500")),
            lan_port_input: cx.new(|cx| InputState::new(window, cx).placeholder("3790")),
            lan_pwd_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Enter password")
                    .masked(true)
            }),
            lan_pwd_confirm_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Re-enter password")
                    .masked(true)
            }),
        };

        let ext_mcps = ExternalMcpsState::new(window, cx);

        Self {
            store,
            last_hydrated_rev: 0,
            open_dropdown: None,
            create_inst_name_input,
            create_inst_folders: Vec::new(),
            rename_inst_input,
            conv_title_input,
            conv_folder: "all".to_string(),
            instr_title_input,
            instr_content_input,
            instr_folder: "all".to_string(),
            instr_enabled: true,
            rule_content_input,
            rule_folder: String::new(),
            rule_file: "AGENTS.md".to_string(),
            settings_form,
            ext_mcps,
            ts_guide: TailscaleGuideState::default(),
            chrome_guide: ChromeExtGuideState::default(),
            rotation_state: RotationReminderState::default(),
        }
    }

    fn hydrate_for_modal(
        &mut self,
        modal: &ActiveModal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_dropdown = None;
        match modal {
            ActiveModal::CreateInstance => {
                self.create_inst_folders.clear();
                self.create_inst_name_input.update(cx, |i, cx| {
                    i.set_value("", window, cx);
                    i.focus(window, cx);
                });
            }
            ActiveModal::RenameInstance { inst_id } => {
                let current_name = self
                    .store
                    .read(cx)
                    .instance_by_id(inst_id)
                    .map(|i| i.name.clone())
                    .unwrap_or_default();
                self.rename_inst_input.update(cx, |i, cx| {
                    i.set_value(current_name, window, cx);
                    i.focus(window, cx);
                });
            }
            ActiveModal::NewConversation { folder, .. } => {
                self.conv_folder = if folder.trim().is_empty() {
                    "all".to_string()
                } else {
                    folder.clone()
                };
                self.conv_title_input.update(cx, |i, cx| {
                    i.set_value("", window, cx);
                    i.focus(window, cx);
                });
            }
            ActiveModal::RenameConversation { inst_id, conv_id } => {
                let current_title = self
                    .store
                    .read(cx)
                    .instance_by_id(inst_id)
                    .and_then(|i| i.conversations.iter().find(|c| &c.id == conv_id))
                    .map(|c| c.title.clone())
                    .unwrap_or_default();
                self.conv_title_input.update(cx, |i, cx| {
                    i.set_value(current_title, window, cx);
                    i.focus(window, cx);
                });
            }
            ActiveModal::InstanceInstruction {
                inst_id,
                instr_id,
                folder,
            } => {
                let existing = instr_id.as_deref().and_then(|iid| {
                    self.store
                        .read(cx)
                        .instance_by_id(inst_id)
                        .and_then(|i| i.custom_instructions.iter().find(|x| x.id == iid).cloned())
                });
                if let Some(item) = existing {
                    self.instr_folder = if item.folder.trim().is_empty() {
                        "all".to_string()
                    } else {
                        item.folder
                    };
                    self.instr_enabled = item.enabled;
                    self.instr_title_input.update(cx, |i, cx| {
                        i.set_value(item.title, window, cx);
                        i.focus(window, cx);
                    });
                    self.instr_content_input.update(cx, |t, cx| {
                        t.set_value(item.content, window, cx);
                    });
                } else {
                    self.instr_folder = if folder.trim().is_empty() {
                        "all".to_string()
                    } else {
                        folder.clone()
                    };
                    self.instr_enabled = true;
                    self.instr_title_input.update(cx, |i, cx| {
                        i.set_value("", window, cx);
                        i.focus(window, cx);
                    });
                    self.instr_content_input.update(cx, |t, cx| {
                        t.set_value("", window, cx);
                    });
                }
            }
            ActiveModal::RuleEditor { folder, file_name } => {
                let fallback_folder = self
                    .store
                    .read(cx)
                    .selected_instance()
                    .map(|i| self.store.read(cx).viewed_folder_path(i))
                    .unwrap_or_default();
                self.rule_folder = if folder.trim().is_empty() {
                    fallback_folder
                } else {
                    folder.clone()
                };
                self.rule_file = if file_name.trim().is_empty() {
                    "AGENTS.md".to_string()
                } else {
                    file_name.clone()
                };
                let existing = find_cached_rule_content(
                    &self.store,
                    &self.rule_folder,
                    &self.rule_file,
                    cx,
                )
                .unwrap_or_default();
                self.rule_content_input.update(cx, |t, cx| {
                    t.set_value(existing, window, cx);
                    t.focus(window, cx);
                });
            }
            ActiveModal::Settings { tab } => {
                let settings = self.store.read(cx).settings.clone();
                self.settings_form.hydrate(tab, &settings, window, cx);
                let this_handle = cx.entity().clone();
                refresh_lan_status(this_handle.clone(), cx);
                refresh_chrome_ext_info(this_handle, cx);
            }
            ActiveModal::ExternalMcps => {
                self.ext_mcps.editor_open = false;
                self.ext_mcps.editing_index = None;
                self.ext_mcps.test_message.clear();
                let this_handle = cx.entity().clone();
                refresh_ext_oauth_statuses(this_handle, &self.store, cx);
            }
            ActiveModal::TailscaleGuide => {
                self.ts_guide.checking = true;
                self.ts_guide.status_text =
                    "Checking local Tailscale CLI & Funnel status…".to_string();
                let this_handle = cx.entity().clone();
                fetch_tailscale_status(this_handle, cx);
            }
            ActiveModal::ChromeExtGuide => {
                self.chrome_guide.syncing = true;
                let this_handle = cx.entity().clone();
                fetch_chrome_ext_guide(this_handle, cx);
            }
            ActiveModal::RotationReminder => {
                self.rotation_state = RotationReminderState {
                    loading: true,
                    ..RotationReminderState::default()
                };
                let this_handle = cx.entity().clone();
                fetch_rotation_reminder(this_handle, cx);
            }
            _ => {}
        }
    }

    /// Close any open dropdown inside the active modal. Returns `true` if one was open.
    pub fn close_open_dropdown(&mut self, cx: &mut Context<Self>) -> bool {
        if self.open_dropdown.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }
}

impl Render for ModalHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (modal, rev) = {
            let snap = self.store.read(cx);
            (snap.active_modal.clone(), snap.modal_open_rev)
        };

        let Some(active_modal) = modal else {
            return div().into_any_element();
        };

        if rev != self.last_hydrated_rev {
            self.last_hydrated_rev = rev;
            self.hydrate_for_modal(&active_modal, window, cx);
        }

        let p = *LatchPalette::global(cx);
        let viewport = window.viewport_size();
        let host_entity = cx.entity().clone();
        let store_bg = self.store.clone();
        let is_settings = matches!(active_modal, ActiveModal::Settings { .. });
        let orig_scale = self.store.read(cx).settings.ui_scale;
        let orig_theme = self.store.read(cx).settings.theme.clone();

        let card: gpui_kit::AnyElement = match active_modal {
            ActiveModal::Confirm {
                title,
                message,
                confirm_label,
                action,
            } => render_confirm_modal(&self.store, title, message, confirm_label, action, p)
                .into_any_element(),
            ActiveModal::CommandLog { inst_id, cmd_id } => {
                render_command_log_modal(&self.store, &inst_id, &cmd_id, p, cx).into_any_element()
            }
            ActiveModal::CreateInstance => render_create_instance_modal(
                &host_entity,
                &self.store,
                &self.create_inst_name_input,
                &self.create_inst_folders,
                p,
            )
            .into_any_element(),
            ActiveModal::RenameInstance { inst_id } => render_rename_instance_modal(
                &self.store,
                inst_id,
                &self.rename_inst_input,
                p,
                cx,
            )
            .into_any_element(),
            ActiveModal::DeleteInstance { inst_id } => {
                render_delete_instance_modal(&self.store, inst_id, p, cx).into_any_element()
            }
            ActiveModal::NewConversation { inst_id, .. } => render_conv_modal(
                &host_entity,
                &self.store,
                inst_id,
                None,
                &self.conv_title_input,
                &self.conv_folder,
                self.open_dropdown.as_deref() == Some("conv-folder"),
                p,
                cx,
            )
            .into_any_element(),
            ActiveModal::RenameConversation { inst_id, conv_id } => render_conv_modal(
                &host_entity,
                &self.store,
                inst_id,
                Some(conv_id),
                &self.conv_title_input,
                &self.conv_folder,
                false,
                p,
                cx,
            )
            .into_any_element(),
            ActiveModal::InstanceInstruction {
                inst_id, instr_id, ..
            } => render_instruction_modal(
                &host_entity,
                &self.store,
                inst_id,
                instr_id,
                &self.instr_title_input,
                &self.instr_content_input,
                &self.instr_folder,
                self.instr_enabled,
                self.open_dropdown.as_deref() == Some("instr-folder"),
                p,
                cx,
            )
            .into_any_element(),
            ActiveModal::RuleEditor { .. } => render_rule_editor_modal(
                &host_entity,
                &self.store,
                &self.rule_content_input,
                &self.rule_folder,
                &self.rule_file,
                self.open_dropdown.as_deref(),
                p,
                cx,
            )
            .into_any_element(),
            ActiveModal::Settings { .. } => render_settings_modal(
                &self.settings_form,
                self.open_dropdown.as_deref(),
                &host_entity,
                &self.store,
                viewport,
                p,
                cx,
            )
            .into_any_element(),
            ActiveModal::ExternalMcps => render_external_mcps_modal(
                &self.ext_mcps,
                self.open_dropdown.as_deref(),
                &host_entity,
                &self.store,
                viewport,
                p,
                cx,
            )
            .into_any_element(),
            ActiveModal::TailscaleGuide => {
                render_tailscale_guide_modal(&self.ts_guide, &host_entity, &self.store, viewport, p)
                    .into_any_element()
            }
            ActiveModal::ChromeExtGuide => render_chrome_ext_guide_modal(
                &self.chrome_guide,
                &host_entity,
                &self.store,
                viewport,
                p,
            )
            .into_any_element(),
            ActiveModal::LinkRegenerated => {
                render_link_regenerated_modal(&self.store, viewport, p, cx).into_any_element()
            }
            ActiveModal::RotationReminder => render_rotation_reminder_modal(
                &self.rotation_state,
                &host_entity,
                &self.store,
                viewport,
                p,
                cx,
            )
            .into_any_element(),
        };

        let host_dismiss_dd = host_entity.clone();
        let card_shell = div()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                host_dismiss_dd.update(cx, |m, cx| {
                    m.close_open_dropdown(cx);
                });
            })
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .child(card)
            .with_animation(
                SharedString::from(format!("modal-enter-{rev}")),
                Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                |el, delta| el.opacity(delta).mt(px((1.0 - delta) * 10.0)),
            );

        let backdrop = div()
            .id("modal-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui_kit::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Left, move |_, win, cx| {
                cx.stop_propagation();
                if is_settings {
                    let is_dark = crate::theme::apply_latch_theme(&orig_theme, Some(win), cx);
                    crate::theme::apply_ui_scale(orig_scale, win, cx);
                    store_bg.update(cx, |s, cx| {
                        s.resolved_is_dark = is_dark;
                        s.close_modal(cx);
                    });
                } else {
                    store_bg.update(cx, |s, cx| {
                        s.close_modal(cx);
                    });
                }
            })
            .child(card_shell);

        deferred(backdrop).with_priority(20).into_any_element()
    }
}
