use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::component::TitleBar;
use gpui_kit::{px, size, AnyWindowHandle, App, AppContext, Bounds, Entity, Global, Window, WindowBounds, WindowOptions};
use latch_core::{
    AssetResolver, CoreEvent, CoreState, DispatchOutcome, NotifierHandle, NotifierUiCommand,
};
use latch_protocol::LatchInvokeRequest;
use serde_json::{json, Value};

use crate::audio::AudioEngine;
use crate::state::models::{
    build_editable_context_template, folder_label, format_time_short, ArchivedConversation,
    ConversationItem, CustomInstructionItem, InstanceView, ProjectRuleItem, SkillSummaryItem,
    WorkspaceIntel,
};
use crate::state::{
    AppStore, ConfirmAction, RightPreviewKind, RightPreviewState, RightSubTab, ToastKind,
};
use crate::windows::toast_window::ToastOverlayState;

static NEXT_INVOKE_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_INTEL_FETCH_GEN: AtomicU64 = AtomicU64::new(1);

/// Events pumped from Tokio / OS threads into the GPUI main loop.
#[derive(Debug)]
#[allow(dead_code)]
pub enum BridgeEvent {
    Core(CoreEvent),
    Notifier(NotifierUiCommand),
    TrayShow,
    TrayTestToast,
    TrayQuit,
    SmokeTimeout,
}

/// Global handle linking GPUI views directly to `latch-core` and Tokio without any WebView IPC.
#[derive(Clone)]
#[allow(dead_code)]
pub struct CoreBridge {
    pub core: CoreState,
    pub notifier: NotifierHandle,
    pub notifier_port: u16,
    pub assets: Arc<AssetResolver>,
    pub rt: tokio::runtime::Handle,
    pub store: Entity<AppStore>,
    pub toast_state: Entity<ToastOverlayState>,
    pub audio: AudioEngine,
    pub has_tray_flag: Arc<AtomicBool>,
    pub quitting_flag: Arc<AtomicBool>,
    pub main_window_opening: Arc<AtomicBool>,
    pub main_window: Arc<Mutex<Option<AnyWindowHandle>>>,
    pub saved_main_bounds: Arc<Mutex<Option<WindowBounds>>>,
    pub toast_window: Arc<Mutex<Option<AnyWindowHandle>>>,
}

impl Global for CoreBridge {}

impl CoreBridge {
    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn has_tray(&self) -> bool {
        self.has_tray_flag.load(Ordering::Relaxed)
    }

    pub fn is_quitting(&self) -> bool {
        self.quitting_flag.load(Ordering::SeqCst)
    }

    pub fn mark_quitting(&self) {
        self.quitting_flag.store(true, Ordering::SeqCst);
    }

    pub fn set_main_window(&self, handle: AnyWindowHandle) {
        if let Ok(mut guard) = self.main_window.lock() {
            *guard = Some(handle);
        }
    }

    pub fn get_main_window(&self) -> Option<AnyWindowHandle> {
        self.main_window.lock().ok().and_then(|g| *g)
    }

    pub fn clear_main_window(&self) {
        if let Ok(mut guard) = self.main_window.lock() {
            *guard = None;
        }
    }

    pub fn save_main_window_bounds(&self, bounds: WindowBounds) {
        if let Ok(mut guard) = self.saved_main_bounds.lock() {
            *guard = Some(bounds);
        }
    }

    /// Unload and destroy the GPUI main window when minimizing to system tray so its
    /// DirectX 11 swapchain, depth stencil, and texture atlases are freed while idle.
    /// `AppStore` stays alive in memory and `show_main_window` recreates the window on demand.
    pub fn hide_main_window_to_tray(&self, window: &mut Window, cx: &mut App) {
        self.save_main_window_bounds(window.window_bounds());
        self.clear_main_window();
        #[cfg(target_os = "windows")]
        if let Some(hwnd) = crate::theme::raw_hwnd(window) {
            crate::win32_overlay::hide_toast_window(hwnd);
        }
        window.remove_window();
        #[cfg(target_os = "windows")]
        {
            crate::win32_overlay::trim_process_working_set();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(220))
                    .await;
                crate::win32_overlay::trim_process_working_set();
            })
            .detach();
        }
        #[cfg(not(target_os = "windows"))]
        let _ = cx;
    }

    /// Open the main GPUI dashboard window (recreating it from persistent `AppStore` if it was
    /// previously unloaded to the system tray).
    pub fn open_main_window(&self, show: bool, cx: &mut App) {
        if let Some(handle) = self.get_main_window() {
            if show {
                let ok = handle
                    .update(cx, |_, window, cx| {
                        #[cfg(target_os = "windows")]
                        if let Some(hwnd) = crate::theme::raw_hwnd(window) {
                            crate::win32_overlay::bring_window_to_front(hwnd);
                        }
                        window.activate_window();
                        cx.activate(true);
                    })
                    .is_ok();
                if ok {
                    return;
                }
                self.clear_main_window();
            } else {
                return;
            }
        }

        if self.main_window_opening.swap(true, Ordering::SeqCst) {
            return;
        }

        let saved_bounds = self.saved_main_bounds.lock().ok().and_then(|g| *g);
        let window_bounds = saved_bounds.unwrap_or_else(|| {
            let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
            WindowBounds::Windowed(bounds)
        });
        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            window_min_size: Some(size(px(900.0), px(620.0))),
            show,
            ..TitleBar::window_options()
        };

        let (ui_scale, theme_setting) = {
            let s = self.store.read(cx);
            (s.settings.ui_scale, s.settings.theme.clone())
        };
        let store_for_win = self.store.clone();
        let bridge_for_win = self.clone();

        let open_task = gpui_kit::open_window(options, cx, move |window, cx| {
            crate::theme::apply_latch_theme(&theme_setting, Some(window), cx);
            crate::theme::apply_ui_scale(ui_scale, window, cx);
            cx.new(|cx| crate::windows::main_window::MainWindowView::new(store_for_win, window, cx))
        });

        cx.spawn(async move |cx| {
            let res = open_task.await;
            bridge_for_win
                .main_window_opening
                .store(false, Ordering::SeqCst);
            if let Ok((handle, _)) = res {
                bridge_for_win.set_main_window(handle);
                if show {
                    cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            #[cfg(target_os = "windows")]
                            if let Some(hwnd) = crate::theme::raw_hwnd(window) {
                                crate::win32_overlay::bring_window_to_front(hwnd);
                            }
                            window.activate_window();
                            cx.activate(true);
                        });
                    });
                }
            }
        })
        .detach();
    }

    pub fn set_toast_window(&self, handle: AnyWindowHandle) {
        if let Ok(mut guard) = self.toast_window.lock() {
            *guard = Some(handle);
        }
    }

    pub fn get_toast_window(&self) -> Option<AnyWindowHandle> {
        self.toast_window.lock().ok().and_then(|g| *g)
    }

    pub fn clear_toast_window(&self) {
        if let Ok(mut guard) = self.toast_window.lock() {
            *guard = None;
        }
    }

    /// Close any open toast overlay window cleanly so no floating HWND lingers during quit.
    pub fn close_toast_window(&self, cx: &mut App) {
        crate::windows::toast_window::invalidate_pending_toast_layout();
        if let Some(handle) = self.get_toast_window() {
            let _ = handle.update(cx, |_, window, _| {
                #[cfg(target_os = "windows")]
                if let Some(hwnd) = crate::theme::raw_hwnd(window) {
                    crate::win32_overlay::hide_toast_window(hwnd);
                }
                window.remove_window();
            });
            self.clear_toast_window();
        }
    }

    /// Initiate a clean application exit (closing all windows and posting quit).
    pub fn request_app_quit(&self, cx: &mut App) {
        self.mark_quitting();
        self.close_toast_window(cx);
        if let Some(handle) = self.get_main_window() {
            let _ = handle.update(cx, |_, window, _| {
                window.remove_window();
            });
        }
        cx.quit();
        // Guard against Win32 modal tray menu loops (TrackPopupMenu) swallowing the first WM_QUIT.
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(80))
                .await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    /// Raise and focus the main GPUI window (recreating it from `AppStore` if unloaded to tray).
    pub fn show_main_window(&self, cx: &mut App) {
        self.open_main_window(true, cx);
    }

    /// Dispatch any existing `CoreState` channel asynchronously on Tokio and deliver the
    /// `DispatchOutcome` back on the GPUI foreground thread.
    pub fn invoke<F>(&self, channel: &'static str, args: Vec<Value>, cx: &mut App, on_done: F)
    where
        F: FnOnce(DispatchOutcome, &mut App) + 'static,
    {
        let req = LatchInvokeRequest {
            id: NEXT_INVOKE_ID.fetch_add(1, Ordering::Relaxed),
            channel: channel.to_string(),
            args,
        };
        let core = self.core.clone();
        let rt = self.rt.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.spawn(async move {
            let outcome = core.dispatch_async(req).await;
            let _ = tx.send(outcome);
        });
        cx.spawn(async move |cx| {
            if let Ok(outcome) = rx.await {
                cx.update(|cx| on_done(outcome, cx));
            }
        })
        .detach();
    }

    /// Fire-and-forget invoke that reports any backend error as an in-app toast.
    pub fn invoke_toast(
        &self,
        channel: &'static str,
        args: Vec<Value>,
        success_msg: Option<String>,
        cx: &mut App,
    ) {
        let store = self.store.clone();
        self.invoke(channel, args, cx, move |outcome, cx| {
            if outcome.response.ok {
                if let Some(msg) = success_msg {
                    store.update(cx, |s, cx| s.push_toast(msg, ToastKind::Success, cx));
                }
            } else {
                let err = outcome
                    .response
                    .error
                    .unwrap_or_else(|| "Action failed".to_string());
                store.update(cx, |s, cx| s.push_toast(err, ToastKind::Error, cx));
            }
        });
    }

    /// Refresh workspace intel (git status, rules, skills) for the currently selected instance/filter.
    /// Uses a monotonic generation guard so slower background scans from an earlier click can never
    /// overwrite a newer folder or "All Folders" selection.
    pub fn refresh_intel_for_current(&self, cx: &mut App) {
        let arg = {
            let snap = self.store.read(cx);
            let Some(inst) = snap.selected_instance() else {
                return;
            };
            if snap.folder_filter.eq_ignore_ascii_case("all") {
                let sorted = inst.sorted_folders();
                let list = if !sorted.active.is_empty() {
                    sorted.active
                } else {
                    sorted.ordered
                };
                Value::Array(list.into_iter().map(Value::String).collect())
            } else {
                Value::String(snap.viewed_folder_path(inst))
            }
        };
        let gen = NEXT_INTEL_FETCH_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        let store = self.store.clone();
        self.invoke("latch:get-workspace-intel", vec![arg], cx, move |outcome, cx| {
            if NEXT_INTEL_FETCH_GEN.load(Ordering::SeqCst) != gen {
                return;
            }
            if let Some(val) = outcome.response.result {
                if let Ok(parsed) = serde_json::from_value::<WorkspaceIntel>(val) {
                    store.update(cx, |s, cx| {
                        s.intel_cache = parsed;
                        cx.notify();
                    });
                }
            }
        });
    }

    /// Open a conversation in the Right Docked Preview Panel (loading living context markdown
    /// and optionally starting inline edit mode or expanding the latest step diff).
    pub fn open_conversation_preview(
        &self,
        inst: &InstanceView,
        conv: &ConversationItem,
        sub_tab: RightSubTab,
        start_editing: bool,
        cx: &mut App,
    ) {
        let is_all_scope = conv.folder.trim().eq_ignore_ascii_case("all");
        let storage_folder = if !is_all_scope && !conv.folder.trim().is_empty() {
            conv.folder.clone()
        } else {
            inst.project_dir.clone()
        };
        let workspace_display = if is_all_scope {
            "All Folders".to_string()
        } else {
            storage_folder.clone()
        };
        let cp_key = if !conv.latest_checkpoint_id.is_empty() {
            conv.latest_checkpoint_id.clone()
        } else {
            conv.id.clone()
        };
        let brand_title = self.store.read(cx).brand_title().to_string();
        let inst_id = inst.id.clone();
        let conv_clone = conv.clone();
        let bridge = self.clone();
        let store = self.store.clone();

        // Build immediate fallback markdown so the panel updates synchronously before IO returns.
        let mut fallback_md = format!(
            "# {}\n\n- **Conversation ID:** `{}`\n- **Workspace:** `{}`\n- **Updated:** {}\n",
            conv.display_title(),
            conv.id,
            workspace_display,
            format_time_short(if conv.updated_at > 0 {
                conv.updated_at
            } else {
                conv.created_at
            })
        );
        if !conv.steps.is_empty() {
            fallback_md.push_str("\n## Recent File Edits\n");
            let start = conv.steps.len().saturating_sub(20);
            for s in &conv.steps[start..] {
                let reverted_str = if s.reverted { " *(reverted)*" } else { "" };
                fallback_md.push_str(&format!(
                    "- **#{}** `{}` `{}` (+{}/-{}){}\n",
                    s.index,
                    s.effective_op().to_ascii_uppercase(),
                    s.path,
                    s.added,
                    s.removed,
                    reverted_str
                ));
            }
        } else {
            fallback_md.push_str(
                "\nNo living context summary written yet. As edits and milestones happen, `compact_context` updates this conversation in place automatically.",
            );
        }

        let rid = conv.resume_ref();
        let meta_line = if rid != conv.id {
            format!(
                "{} · {}",
                conv.id,
                format_time_short(if conv.updated_at > 0 {
                    conv.updated_at
                } else {
                    conv.created_at
                })
            )
        } else {
            format_time_short(if conv.updated_at > 0 {
                conv.updated_at
            } else {
                conv.created_at
            })
        };

        let storage_folder_for_cb = storage_folder.clone();
        let fallback_for_cb = fallback_md.clone();
        let meta_for_cb = meta_line.clone();

        self.invoke(
            "latch:get-checkpoint-detail",
            vec![json!({ "folderPath": storage_folder, "checkpointId": cp_key })],
            cx,
            move |outcome, cx| {
                let content = outcome
                    .response
                    .result
                    .as_ref()
                    .and_then(|v| v.get("content"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(String::from);

                let has_saved_file = content.is_some();
                let md = content.unwrap_or(fallback_for_cb);
                let draft = if start_editing {
                    if has_saved_file {
                        md.clone()
                    } else {
                        build_editable_context_template(
                            &brand_title,
                            &conv_clone,
                            &storage_folder_for_cb,
                        )
                    }
                } else {
                    String::new()
                };

                let eff_tab = if start_editing {
                    RightSubTab::Markdown
                } else {
                    sub_tab
                };

                store.update(cx, |s, cx| {
                    let rev = if start_editing {
                        s.bump_editor_sync_rev()
                    } else {
                        s.next_editor_sync_rev
                    };
                    s.set_right_preview(
                        RightPreviewState {
                            kind: RightPreviewKind::Conversation,
                            id: conv_clone.id.clone(),
                            inst_id: inst_id.clone(),
                            title: conv_clone.display_title().to_string(),
                            folder: storage_folder_for_cb.clone(),
                            meta_line: meta_for_cb,
                            badge_primary: rid.clone(),
                            badge_secondary: folder_label(&conv_clone.folder),
                            has_saved_file,
                            markdown: md,
                            sub_tab: eff_tab,
                            editing: start_editing,
                            draft,
                            editor_sync_rev: rev,
                            extra_path: String::new(),
                            enabled_flag: true,
                        },
                        cx,
                    );
                });

                // If opening directly on File Changes, ensure the latest step is expanded & loaded.
                if eff_tab == RightSubTab::Changes {
                    if let Some(last_step) = conv_clone.steps.last() {
                        let key = format!("{}:{}", conv_clone.id, last_step.id);
                        let any_open = {
                            let snap = store.read(cx);
                            conv_clone.steps.iter().any(|st| {
                                snap.expanded_diff_steps
                                    .contains(&format!("{}:{}", conv_clone.id, st.id))
                            })
                        };
                        if !any_open {
                            store.update(cx, |s, cx| {
                                s.expanded_diff_steps.insert(key.clone());
                                cx.notify();
                            });
                        }
                        bridge.ensure_step_diff_loaded(
                            inst_id,
                            conv_clone.id.clone(),
                            last_step.id.clone(),
                            cx,
                        );
                    }
                }
            },
        );
    }

    /// Open a standalone checkpoint in the Right Docked Preview Panel.
    #[allow(dead_code)]
    pub fn open_checkpoint_preview(
        &self,
        inst_id: String,
        folder_path: String,
        checkpoint_id: String,
        start_editing: bool,
        cx: &mut App,
    ) {
        let store = self.store.clone();
        self.invoke(
            "latch:get-checkpoint-detail",
            vec![json!({ "folderPath": folder_path, "checkpointId": checkpoint_id })],
            cx,
            move |outcome, cx| {
                let Some(val) = outcome.response.result.filter(|v| !v.is_null()) else {
                    store.update(cx, |s, cx| {
                        s.push_toast("Checkpoint file not found", ToastKind::Error, cx);
                    });
                    return;
                };
                let id = val
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(&checkpoint_id)
                    .to_string();
                let short_id = val
                    .get("shortId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&id)
                    .to_string();
                let title = val
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Saved Context Checkpoint")
                    .to_string();
                let folder = val
                    .get("folder")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&folder_path)
                    .to_string();
                let created_at = val.get("createdAt").and_then(Value::as_u64).unwrap_or(0);
                let md = val
                    .get("content")
                    .or_else(|| val.get("summaryPreview"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let draft = if start_editing { md.clone() } else { String::new() };
                store.update(cx, |s, cx| {
                    let rev = if start_editing {
                        s.bump_editor_sync_rev()
                    } else {
                        s.next_editor_sync_rev
                    };
                    s.set_right_preview(
                        RightPreviewState {
                            kind: RightPreviewKind::Checkpoint,
                            id: id.clone(),
                            inst_id,
                            title,
                            folder: folder.clone(),
                            meta_line: format!("{id} · {}", format_time_short(created_at)),
                            badge_primary: short_id,
                            badge_secondary: folder_label(&folder),
                            has_saved_file: true,
                            markdown: md,
                            sub_tab: RightSubTab::Markdown,
                            editing: start_editing,
                            draft,
                            editor_sync_rev: rev,
                            extra_path: String::new(),
                            enabled_flag: true,
                        },
                        cx,
                    );
                });
            },
        );
    }

    pub fn open_instruction_preview(
        &self,
        inst: &InstanceView,
        item: &CustomInstructionItem,
        cx: &mut App,
    ) {
        let scope = if item.folder.is_empty() || item.folder.eq_ignore_ascii_case("all") {
            "All Folders".to_string()
        } else {
            folder_label(&item.folder)
        };
        let status = if item.enabled { "Enabled" } else { "Disabled" };
        let md = format!(
            "# {}\n\n- **Scope:** {scope}\n- **Status:** {status}\n\n---\n\n{}",
            item.title, item.content
        );
        self.store.update(cx, |s, cx| {
            s.set_right_preview(
                RightPreviewState {
                    kind: RightPreviewKind::Instruction,
                    id: item.id.clone(),
                    inst_id: inst.id.clone(),
                    title: if item.title.is_empty() {
                        "Custom Instruction".to_string()
                    } else {
                        item.title.clone()
                    },
                    folder: item.folder.clone(),
                    meta_line: if item.enabled {
                        "Active in MCP instructions".to_string()
                    } else {
                        "Disabled".to_string()
                    },
                    badge_primary: "Instance Instruction".to_string(),
                    badge_secondary: scope,
                    has_saved_file: true,
                    markdown: md,
                    sub_tab: RightSubTab::Markdown,
                    editing: false,
                    draft: String::new(),
                    editor_sync_rev: s.next_editor_sync_rev,
                    extra_path: String::new(),
                    enabled_flag: item.enabled,
                },
                cx,
            );
        });
    }

    pub fn open_rule_preview(&self, rule: &ProjectRuleItem, cx: &mut App) {
        self.store.update(cx, |s, cx| {
            s.set_right_preview(
                RightPreviewState {
                    kind: RightPreviewKind::Rule,
                    id: rule.path.clone(),
                    inst_id: s.selected_instance_id.clone().unwrap_or_default(),
                    title: rule.file_name.clone(),
                    folder: rule.folder.clone(),
                    meta_line: rule.path.clone(),
                    badge_primary: "Project Rule".to_string(),
                    badge_secondary: folder_label(&rule.folder),
                    has_saved_file: true,
                    markdown: rule.content.clone(),
                    sub_tab: RightSubTab::Markdown,
                    editing: false,
                    draft: String::new(),
                    editor_sync_rev: s.next_editor_sync_rev,
                    extra_path: rule.path.clone(),
                    enabled_flag: true,
                },
                cx,
            );
        });
    }

    pub fn open_skill_preview(&self, folder_path: String, skill: &SkillSummaryItem, cx: &mut App) {
        let store = self.store.clone();
        let fallback_name = skill.name.clone();
        let fallback_scope = skill.scope.clone();
        let fallback_path = skill.path.clone();
        self.invoke(
            "latch:read-skill-detail",
            vec![json!({ "folderPath": folder_path, "skillId": skill.id })],
            cx,
            move |outcome, cx| {
                let Some(val) = outcome.response.result.filter(|v| !v.is_null()) else {
                    store.update(cx, |s, cx| {
                        s.push_toast("Could not read skill file", ToastKind::Error, cx);
                    });
                    return;
                };
                let id = val
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(&fallback_name)
                    .to_string();
                let name = val
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&fallback_name)
                    .to_string();
                let scope = val
                    .get("scope")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&fallback_scope)
                    .to_string();
                let file_path = val
                    .get("filePath")
                    .or_else(|| val.get("path"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&fallback_path)
                    .to_string();
                let content = val
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();

                store.update(cx, |s, cx| {
                    s.set_right_preview(
                        RightPreviewState {
                            kind: RightPreviewKind::Skill,
                            id,
                            inst_id: s.selected_instance_id.clone().unwrap_or_default(),
                            title: name,
                            folder: folder_path,
                            meta_line: file_path.clone(),
                            badge_primary: format!("{scope} skill"),
                            badge_secondary: String::new(),
                            has_saved_file: true,
                            markdown: content,
                            sub_tab: RightSubTab::Markdown,
                            editing: false,
                            draft: String::new(),
                            editor_sync_rev: s.next_editor_sync_rev,
                            extra_path: file_path,
                            enabled_flag: true,
                        },
                        cx,
                    );
                });
            },
        );
    }

    pub fn open_archive_preview(&self, item: &ArchivedConversation, cx: &mut App) {
        let cp = item.checkpoints.first();
        let display_title = item.display_title().to_string();
        let source_name = if item.source_instance_name.is_empty() {
            "Deleted Instance"
        } else {
            item.source_instance_name.as_str()
        };
        let md = cp
            .map(|c| {
                if !c.content.is_empty() {
                    c.content.clone()
                } else if !c.summary_preview.is_empty() {
                    c.summary_preview.clone()
                } else {
                    format!("# {display_title}\n\nArchived from **{source_name}**.")
                }
            })
            .unwrap_or_else(|| format!("# {display_title}\n\nArchived from **{source_name}**."));

        self.store.update(cx, |s, cx| {
            s.set_right_preview(
                RightPreviewState {
                    kind: RightPreviewKind::Archive,
                    id: item.id.clone(),
                    inst_id: String::new(),
                    title: display_title,
                    folder: item.folder.clone(),
                    meta_line: format!(
                        "{source_name} · Archived {}",
                        format_time_short(item.archived_at)
                    ),
                    badge_primary: "Archived Chat".to_string(),
                    badge_secondary: folder_label(&item.folder),
                    has_saved_file: true,
                    markdown: md,
                    sub_tab: RightSubTab::Markdown,
                    editing: false,
                    draft: String::new(),
                    editor_sync_rev: s.next_editor_sync_rev,
                    extra_path: String::new(),
                    enabled_flag: true,
                },
                cx,
            );
        });
    }

    pub fn refresh_archived_list(&self, cx: &mut App) {
        let store = self.store.clone();
        self.invoke("latch:list-archived-conversations", vec![], cx, move |outcome, cx| {
            if let Some(Value::Array(items)) = outcome.response.result {
                let parsed: Vec<ArchivedConversation> = items
                    .into_iter()
                    .filter_map(ArchivedConversation::from_value)
                    .collect();
                store.update(cx, |s, cx| {
                    s.archived = parsed;
                    cx.notify();
                });
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bulk_set_intel_enabled(
        &self,
        inst_id: String,
        instruction_ids: Vec<String>,
        rule_paths: Vec<String>,
        skill_ids: Vec<String>,
        enabled: bool,
        toast_msg: String,
        clear_selection: bool,
        cx: &mut App,
    ) {
        let store = self.store.clone();
        self.invoke(
            "latch:bulk-set-intel-enabled",
            vec![json!({
                "id": inst_id,
                "instructionIds": instruction_ids,
                "rulePaths": rule_paths,
                "skillIds": skill_ids,
                "enabled": enabled
            })],
            cx,
            move |outcome, cx| {
                store.update(cx, |s, cx| {
                    if let Some(settings_val) = outcome
                        .response
                        .result
                        .as_ref()
                        .and_then(|v| v.get("settings"))
                    {
                        s.apply_settings_patch(settings_val, cx);
                    }
                    if clear_selection {
                        s.clear_intel_selections(true, cx);
                    }
                    if outcome.response.ok {
                        s.push_toast(toast_msg, ToastKind::Info, cx);
                    } else {
                        s.push_toast("Failed to update Rules & Skills", ToastKind::Error, cx);
                    }
                });
            },
        );
    }

    pub fn fetch_full_command_output<F>(&self, inst_id: String, cmd_id: String, cx: &mut App, on_ready: F)
    where
        F: FnOnce(String, &mut App) + 'static,
    {
        let key = format!("{inst_id}::{cmd_id}");
        if let Some(cached) = self.store.read(cx).cmd_full_output_cache.get(&key).cloned() {
            on_ready(cached, cx);
            return;
        }
        let store = self.store.clone();
        self.invoke(
            "latch:get-command-output",
            vec![json!({ "id": inst_id, "cmdId": cmd_id })],
            cx,
            move |outcome, cx| {
                let output = outcome
                    .response
                    .result
                    .as_ref()
                    .and_then(|v| v.get("output"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                store.update(cx, |s, cx| {
                    s.cmd_full_output_cache.insert(key, output.clone());
                    cx.notify();
                });
                on_ready(output, cx);
            },
        );
    }

    /// Lazy-load a single step's unified diff and cache it in `AppStore.step_diff_cache`.
    pub fn ensure_step_diff_loaded(
        &self,
        inst_id: String,
        conv_id: String,
        step_id: String,
        cx: &mut App,
    ) {
        let key = format!("{conv_id}:{step_id}");
        {
            let snap = self.store.read(cx);
            if snap.step_diff_cache.contains_key(&key) || snap.step_diff_loading.contains(&key) {
                return;
            }
        }
        self.store.update(cx, |s, cx| {
            s.step_diff_loading.insert(key.clone());
            cx.notify();
        });
        let store = self.store.clone();
        self.invoke(
            "latch:get-step-diff",
            vec![json!({
                "conversationId": conv_id,
                "stepId": step_id,
                "instId": inst_id,
            })],
            cx,
            move |outcome, cx| {
                let diff = outcome
                    .response
                    .result
                    .as_ref()
                    .and_then(|v| v.get("diff"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                store.update(cx, |s, cx| {
                    s.step_diff_loading.remove(&key);
                    s.step_diff_cache.insert(key, diff);
                    cx.notify();
                });
            },
        );
    }

    /// Toggle expansion of a step diff card and fetch its diff if needed.
    pub fn toggle_step_diff(
        &self,
        inst_id: String,
        conv_id: String,
        step_id: String,
        cx: &mut App,
    ) {
        let key = format!("{conv_id}:{step_id}");
        let opened = self.store.update(cx, |s, cx| {
            let now_open = if s.expanded_diff_steps.remove(&key) {
                false
            } else {
                s.expanded_diff_steps.insert(key.clone());
                true
            };
            cx.notify();
            now_open
        });
        if opened {
            self.ensure_step_diff_loaded(inst_id, conv_id, step_id, cx);
        }
    }

    /// Jump straight to a specific step's diff in `RightSubTab::Changes` (triggered by clicking a file path in Markdown).
    pub fn jump_to_step_diff(
        &self,
        inst_id: String,
        conv_id: String,
        step_id: String,
        cx: &mut App,
    ) {
        let key = format!("{conv_id}:{step_id}");
        self.store.update(cx, |s, cx| {
            if let Some(p) = s.right_preview.as_mut() {
                p.sub_tab = RightSubTab::Changes;
                p.editing = false;
            }
            s.expanded_diff_steps.insert(key);
            cx.notify();
        });
        self.ensure_step_diff_loaded(inst_id, conv_id, step_id, cx);
    }

    /// Save the currently active inline context editor draft via `latch:save-conversation-context`.
    pub fn save_active_context_edit(&self, cx: &mut App) {
        let payload = {
            let snap = self.store.read(cx);
            let Some(p) = snap.right_preview.as_ref() else {
                return;
            };
            if !p.editing
                || !matches!(
                    p.kind,
                    RightPreviewKind::Conversation | RightPreviewKind::Checkpoint
                )
            {
                return;
            }
            if p.draft.trim().is_empty() {
                let _ = snap;
                self.store.update(cx, |s, cx| {
                    s.push_toast("Context cannot be empty", ToastKind::Error, cx);
                });
                return;
            }
            let inst_id = if !p.inst_id.is_empty() {
                p.inst_id.clone()
            } else {
                snap.selected_instance_id.clone().unwrap_or_default()
            };
            let is_conv = p.kind == RightPreviewKind::Conversation;
            let live_conv = if is_conv {
                snap.instance_by_id(&inst_id)
                    .and_then(|i| i.conversations.iter().find(|c| c.id == p.id))
            } else {
                None
            };
            let checkpoint_id = if is_conv {
                live_conv
                    .and_then(|c| {
                        if !c.latest_checkpoint_id.is_empty() {
                            Some(c.latest_checkpoint_id.clone())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| p.id.clone())
            } else {
                p.id.clone()
            };
            let conversation_id = if is_conv {
                p.id.clone()
            } else {
                String::new()
            };
            let title = if is_conv {
                live_conv
                    .map(|c| c.title.clone())
                    .unwrap_or_else(|| p.title.clone())
            } else {
                p.title.clone()
            };
            json!({
                "id": inst_id,
                "folderPath": p.folder,
                "checkpointId": checkpoint_id,
                "conversationId": conversation_id,
                "title": title,
                "content": p.draft,
            })
        };

        let store = self.store.clone();
        self.invoke(
            "latch:save-conversation-context",
            vec![payload],
            cx,
            move |outcome, cx| {
                if !outcome.response.ok {
                    let err = outcome
                        .response
                        .error
                        .unwrap_or_else(|| "Failed to save conversation context".to_string());
                    store.update(cx, |s, cx| s.push_toast(err, ToastKind::Error, cx));
                    return;
                }
                let saved_content = outcome
                    .response
                    .result
                    .as_ref()
                    .and_then(|v| v.get("detail"))
                    .and_then(|d| d.get("content"))
                    .and_then(Value::as_str)
                    .map(String::from);

                store.update(cx, |s, cx| {
                    if let Some(p) = s.right_preview.as_mut() {
                        if let Some(c) = saved_content {
                            p.markdown = c;
                        } else {
                            p.markdown = p.draft.clone();
                        }
                        p.has_saved_file = true;
                        p.editing = false;
                        p.draft.clear();
                    }
                    s.push_toast("Conversation context saved", ToastKind::Success, cx);
                });
            },
        );
    }

    /// Execute a confirmed destructive action from `ActiveModal::Confirm`.
    pub fn execute_confirm_action(&self, action: ConfirmAction, cx: &mut App) {
        let store = self.store.clone();
        match action {
            ConfirmAction::BulkDeleteConversations { inst_id, conv_ids } => {
                let count = conv_ids.len();
                self.invoke(
                    "latch:bulk-delete-conversations",
                    vec![json!({
                        "id": inst_id,
                        "convIds": conv_ids,
                        "checkpointRefs": []
                    })],
                    cx,
                    move |outcome, cx| {
                        store.update(cx, |s, cx| {
                            s.clear_conv_selections(true, cx);
                            if outcome.response.ok {
                                s.push_toast(
                                    format!("Deleted {count} conversation(s)"),
                                    ToastKind::Info,
                                    cx,
                                );
                            } else {
                                s.push_toast(
                                    outcome
                                        .response
                                        .error
                                        .unwrap_or_else(|| "Delete failed".to_string()),
                                    ToastKind::Error,
                                    cx,
                                );
                            }
                        });
                    },
                );
            }
            ConfirmAction::DeleteConversation {
                inst_id,
                conv_id,
                title,
            } => {
                self.invoke(
                    "latch:delete-conversation",
                    vec![json!({ "id": inst_id, "conversationId": conv_id })],
                    cx,
                    move |outcome, cx| {
                        store.update(cx, |s, cx| {
                            if s.right_preview
                                .as_ref()
                                .is_some_and(|p| p.kind == RightPreviewKind::Conversation && p.id == conv_id)
                            {
                                s.right_preview = None;
                            }
                            if outcome.response.ok {
                                s.push_toast(format!("Deleted \"{title}\""), ToastKind::Info, cx);
                            } else {
                                s.push_toast("Failed to delete conversation", ToastKind::Error, cx);
                            }
                        });
                    },
                );
            }
            ConfirmAction::DeleteCheckpoint {
                inst_id,
                folder,
                checkpoint_id,
            } => {
                self.invoke(
                    "latch:delete-checkpoint",
                    vec![json!({
                        "id": inst_id,
                        "folderPath": folder,
                        "checkpointId": checkpoint_id
                    })],
                    cx,
                    move |outcome, cx| {
                        store.update(cx, |s, cx| {
                            if s.right_preview
                                .as_ref()
                                .is_some_and(|p| p.kind == RightPreviewKind::Checkpoint && p.id == checkpoint_id)
                            {
                                s.right_preview = None;
                            }
                            if outcome.response.ok {
                                s.push_toast("Deleted checkpoint", ToastKind::Info, cx);
                            } else {
                                s.push_toast("Failed to delete checkpoint", ToastKind::Error, cx);
                            }
                        });
                    },
                );
            }
            ConfirmAction::ClearFileHistory { inst_id } => {
                self.invoke_toast(
                    "latch:clear-history",
                    vec![Value::String(inst_id)],
                    Some("Cleared unassigned file activity".to_string()),
                    cx,
                );
            }
            ConfirmAction::RollbackConversation {
                inst_id,
                conv_id,
                to_step_index,
                title,
            } => {
                self.invoke(
                    "latch:rollback-conversation",
                    vec![json!({
                        "id": inst_id,
                        "conversationId": conv_id,
                        "toStepIndex": to_step_index,
                    })],
                    cx,
                    move |outcome, cx| {
                        let ok = outcome
                            .response
                            .result
                            .as_ref()
                            .and_then(|v| v.get("ok"))
                            .and_then(Value::as_bool)
                            .unwrap_or(outcome.response.ok);
                        let reverted = outcome
                            .response
                            .result
                            .as_ref()
                            .and_then(|v| v.get("reverted"))
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        store.update(cx, |s, cx| {
                            if ok {
                                s.push_toast(
                                    format!("Rolled back {reverted} edit(s) in \"{title}\""),
                                    ToastKind::Success,
                                    cx,
                                );
                            } else {
                                let err = outcome
                                    .response
                                    .result
                                    .as_ref()
                                    .and_then(|v| v.get("error"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("Rollback failed")
                                    .to_string();
                                s.push_toast(err, ToastKind::Error, cx);
                            }
                        });
                    },
                );
            }
            ConfirmAction::DeleteArchived { archive_id, title } => {
                self.invoke(
                    "latch:delete-archived-conversation",
                    vec![Value::String(archive_id.clone())],
                    cx,
                    move |outcome, cx| {
                        store.update(cx, |s, cx| {
                            if s.right_preview
                                .as_ref()
                                .is_some_and(|p| p.kind == RightPreviewKind::Archive && p.id == archive_id)
                            {
                                s.right_preview = None;
                            }
                            if outcome.response.ok {
                                s.push_toast(
                                    format!("Deleted archived \"{title}\""),
                                    ToastKind::Info,
                                    cx,
                                );
                            } else {
                                s.push_toast("Failed to delete archive", ToastKind::Error, cx);
                            }
                        });
                    },
                );
            }
            ConfirmAction::BulkDeleteInstructions {
                inst_id,
                instruction_ids,
            } => {
                let n = instruction_ids.len();
                self.invoke(
                    "latch:bulk-delete-instructions",
                    vec![json!({ "id": inst_id, "instructionIds": instruction_ids })],
                    cx,
                    move |outcome, cx| {
                        store.update(cx, |s, cx| {
                            s.clear_intel_selections(true, cx);
                            if outcome.response.ok {
                                s.push_toast(
                                    format!("Deleted {n} instruction(s)"),
                                    ToastKind::Info,
                                    cx,
                                );
                            } else {
                                s.push_toast(
                                    "Failed to delete instructions",
                                    ToastKind::Error,
                                    cx,
                                );
                            }
                        });
                    },
                );
            }
            ConfirmAction::BulkDeleteArchived { archive_ids } => {
                let n = archive_ids.len();
                let arr: Vec<Value> = archive_ids.into_iter().map(Value::String).collect();
                self.invoke(
                    "latch:bulk-delete-archived",
                    vec![Value::Array(arr)],
                    cx,
                    move |outcome, cx| {
                        store.update(cx, |s, cx| {
                            s.clear_archive_selections(true, cx);
                            if outcome.response.ok {
                                s.push_toast(
                                    format!("Deleted {n} archived conversation(s)"),
                                    ToastKind::Info,
                                    cx,
                                );
                            } else {
                                s.push_toast(
                                    "Failed to delete archived conversations",
                                    ToastKind::Error,
                                    cx,
                                );
                            }
                        });
                    },
                );
            }
        }
    }

    /// Open a native OS folder picker off the GUI thread and return the selected path.
    pub fn pick_folder_async<F>(&self, cx: &mut App, on_picked: F)
    where
        F: FnOnce(Option<String>, &mut App) + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn_blocking(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Select Workspace Folder")
                .pick_folder()
                .map(|p| p.to_string_lossy().into_owned());
            let _ = tx.send(picked);
        });
        cx.spawn(async move |cx| {
            if let Ok(picked) = rx.await {
                cx.update(|cx| on_picked(picked, cx));
            }
        })
        .detach();
    }

    /// Open a native multi-folder picker off the GUI thread.
    pub fn pick_folders_async<F>(&self, cx: &mut App, on_picked: F)
    where
        F: FnOnce(Vec<String>, &mut App) + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn_blocking(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Select Workspace Folder(s)")
                .pick_folders()
                .map(|list| {
                    list.into_iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            let _ = tx.send(picked);
        });
        cx.spawn(async move |cx| {
            if let Ok(picked) = rx.await {
                cx.update(|cx| on_picked(picked, cx));
            }
        })
        .detach();
    }

    /// Pick a custom brand icon (SVG/PNG/WebP/JPG up to 350 KB) and return a base64 data URI.
    pub fn pick_brand_icon_async<F>(&self, cx: &mut App, on_picked: F)
    where
        F: FnOnce(Result<Option<String>, String>, &mut App) + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn_blocking(move || {
            let res = (|| -> Result<Option<String>, String> {
                let Some(path) = rfd::FileDialog::new()
                    .set_title("Select Brand Icon (SVG, PNG, or WebP)")
                    .add_filter("Images", &["svg", "png", "webp", "jpg", "jpeg"])
                    .pick_file()
                else {
                    return Ok(None);
                };
                let bytes = std::fs::read(&path)
                    .map_err(|e| format!("Failed to read icon file: {e}"))?;
                if bytes.len() > 350 * 1024 {
                    return Err("Icon file exceeds 350 KB limit.".to_string());
                }
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let mime = match ext.as_str() {
                    "svg" => "image/svg+xml",
                    "png" => "image/png",
                    "webp" => "image/webp",
                    "jpg" | "jpeg" => "image/jpeg",
                    _ => return Err("Unsupported image format.".to_string()),
                };
                use base64::Engine;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Ok(Some(format!("data:{mime};base64,{b64}")))
            })();
            let _ = tx.send(res);
        });
        cx.spawn(async move |cx| {
            if let Ok(res) = rx.await {
                cx.update(|cx| on_picked(res, cx));
            }
        })
        .detach();
    }

    /// Pick a native folder and immediately attach it to the given instance.
    pub fn pick_and_attach_folder(&self, inst_id: String, cx: &mut App) {
        let bridge = self.clone();
        self.pick_folder_async(cx, move |picked, cx| {
            let Some(folder) = picked else {
                return;
            };
            let label = folder_label(&folder);
            bridge.invoke_toast(
                "latch:add-folder-to-instance",
                vec![json!({ "id": inst_id, "folderPath": folder })],
                Some(format!("Attached \"{label}\"")),
                cx,
            );
        });
    }

    /// Pick `tailscale.exe` via native file picker off the GUI thread.
    pub fn pick_tailscale_exe_async<F>(&self, cx: &mut App, on_picked: F)
    where
        F: FnOnce(Option<String>, &mut App) + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn_blocking(move || {
            let mut dlg = rfd::FileDialog::new().set_title("Locate Tailscale CLI");
            #[cfg(target_os = "windows")]
            {
                dlg = dlg.add_filter("Executable", &["exe"]);
            }
            let picked = dlg.pick_file().map(|p| p.to_string_lossy().into_owned());
            let _ = tx.send(picked);
        });
        cx.spawn(async move |cx| {
            if let Ok(picked) = rx.await {
                cx.update(|cx| on_picked(picked, cx));
            }
        })
        .detach();
    }
}
