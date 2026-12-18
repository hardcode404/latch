use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Icon;
use gpui_kit::{
    deferred, div, ease_out_quint, prelude::FluentBuilder as _, px, Animation, AnimationExt as _,
    App, ClipboardItem, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::models::{
    build_resume_prompt, folder_label, format_time_short, ConvContextStats, ConversationItem,
    FileHistoryEntry, InstanceView,
};
use crate::state::{
    ActiveModal, AppStore, ConfirmAction, OpenPopup, RightPreviewKind, RightSubTab, ToastKind,
};
use crate::theme::LatchPalette;
use crate::views::helpers::{
    action_btn, calm_btn, context_meter_chip, count_pill, dropdown_item, dropdown_sep, folder_tag,
    icon_btn_xs, icon_size_for_font, op_pill, pin_badge, resume_id_chip, BtnVariant, CalmTone,
};

pub fn render_conversations_tab(
    inst: &InstanceView,
    store: &Entity<AppStore>,
    search_input: &Entity<InputState>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let convs = inst.filtered_conversations(&snap.folder_filter, &snap.conv_search);
    let pinned_set = inst.pinned_ids_set();
    let select_mode = snap.conv_select_mode;
    let selected_count = snap.selected_convs.len();
    let visible_total = convs.len();
    let all_selected = visible_total > 0 && selected_count >= visible_total;
    let dismissed_notice = snap.dismissed_empty_notice;
    let show_file_activity = snap.show_file_activity;
    let file_activity_anim_rev = snap.file_activity_anim_rev;
    let file_activity_animating = snap.file_activity_animating;
    let previewed_conv_id = snap
        .right_preview
        .as_ref()
        .filter(|rp| rp.kind == RightPreviewKind::Conversation)
        .map(|rp| rp.id.clone());
    let copied_resume_id = snap.copied_resume_conv_id.clone();
    let brand_title = snap.brand_title().to_string();
    let open_popup = snap.open_popup.clone();
    let settings = snap.settings.clone();
    let viewed_folder = snap.viewed_folder_path(inst);

    // Toolbar
    let store_sel_mode = store.clone();
    let store_ctx_settings = store.clone();
    let store_new_conv = store.clone();
    let inst_id_new = inst.id.clone();
    let folder_new = viewed_folder.clone();

    let toolbar = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(gpui_kit::Rems(13.0 / 16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Permanent Living Conversations"),
                )
                .child(count_pill(visible_total.to_string(), p)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(
                    div().w(px(275.0)).child(
                        Input::new(search_input)
                            .h(px(30.0))
                            .cleanable(true)
                            .prefix(
                                Icon::new(IconName::Search)
                                    .size(icon_size_for_font(12.0))
                                    .text_color(p.muted),
                            ),
                    ),
                )
                .child(action_btn(
                    "btn-select-conv-mode",
                    if select_mode {
                        "Done Selecting"
                    } else {
                        "Select Items"
                    },
                    None,
                    if select_mode {
                        BtnVariant::SelectActive
                    } else {
                        BtnVariant::Secondary
                    },
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_sel_mode.update(cx, |s, cx| {
                            if s.conv_select_mode {
                                s.clear_conv_selections(true, cx);
                            } else {
                                s.conv_select_mode = true;
                                cx.notify();
                            }
                        });
                    },
                ))
                .child(action_btn(
                    "btn-open-ctx-settings-quick",
                    "Context Settings",
                    None,
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_ctx_settings.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::Settings {
                                    tab: "context".to_string(),
                                },
                                cx,
                            );
                        });
                    },
                ))
                .child(action_btn(
                    "btn-new-conversation",
                    "New Conversation",
                    Some(IconName::Plus),
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_new_conv.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::NewConversation {
                                    inst_id: inst_id_new.clone(),
                                    folder: folder_new.clone(),
                                },
                                cx,
                            );
                        });
                    },
                )),
        );

    // Multi-select bulk bar
    let visible_ids: Vec<String> = convs.iter().map(|c| c.id.clone()).collect();
    let store_sel_all = store.clone();
    let store_bulk_arch = store.clone();
    let store_bulk_del = store.clone();
    let store_clear_sel = store.clone();
    let store_done_sel = store.clone();
    let inst_id_arch = inst.id.clone();
    let inst_id_del = inst.id.clone();

    let bulk_bar = if select_mode || selected_count > 0 {
        Some(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(9.0))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.accent_border)
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(format!("{selected_count} selected")),
                        )
                        .child(action_btn(
                            "btn-select-all-conv",
                            if all_selected {
                                "Deselect All"
                            } else {
                                "Select All"
                            },
                            None,
                            BtnVariant::Secondary,
                            visible_total == 0,
                            true,
                            p,
                            move |_, _, cx| {
                                let ids = visible_ids.clone();
                                store_sel_all.update(cx, |s, cx| {
                                    if !ids.is_empty() && s.selected_convs.len() >= ids.len() {
                                        s.selected_convs.clear();
                                    } else {
                                        for id in ids {
                                            s.selected_convs.insert(id);
                                        }
                                    }
                                    cx.notify();
                                });
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-bulk-archive-conv",
                            "Archive Selected",
                            Some(IconName::Archive),
                            BtnVariant::Secondary,
                            selected_count == 0,
                            true,
                            p,
                            move |_, _, cx| {
                                let ids: Vec<String> = store_bulk_arch
                                    .read(cx)
                                    .selected_convs
                                    .iter()
                                    .cloned()
                                    .collect();
                                if ids.is_empty() {
                                    return;
                                }
                                let n = ids.len();
                                let store_cb = store_bulk_arch.clone();
                                CoreBridge::global(cx).clone().invoke(
                                    "latch:bulk-archive-conversations",
                                    vec![json!({ "id": inst_id_arch, "convIds": ids })],
                                    cx,
                                    move |outcome, cx| {
                                        store_cb.update(cx, |s, cx| {
                                            s.clear_conv_selections(true, cx);
                                            if outcome.response.ok {
                                                s.push_toast(
                                                    format!("Archived {n} conversation(s)"),
                                                    ToastKind::Info,
                                                    cx,
                                                );
                                            } else {
                                                s.push_toast(
                                                    "Bulk archive failed",
                                                    ToastKind::Error,
                                                    cx,
                                                );
                                            }
                                        });
                                    },
                                );
                            },
                        ))
                        .child(action_btn(
                            "btn-bulk-delete-conv",
                            "Delete Selected",
                            Some(IconName::Trash),
                            BtnVariant::DangerOutline,
                            selected_count == 0,
                            true,
                            p,
                            move |_, _, cx| {
                                let ids: Vec<String> = store_bulk_del
                                    .read(cx)
                                    .selected_convs
                                    .iter()
                                    .cloned()
                                    .collect();
                                if ids.is_empty() {
                                    return;
                                }
                                let n = ids.len();
                                store_bulk_del.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::Confirm {
                                            title: format!("Delete {n} Selected Item(s)?"),
                                            message: format!(
                                                "Permanently delete {n} conversation(s)? This cannot be undone."
                                            ),
                                            confirm_label: "Delete".to_string(),
                                            action: ConfirmAction::BulkDeleteConversations {
                                                inst_id: inst_id_del.clone(),
                                                conv_ids: ids,
                                            },
                                        },
                                        cx,
                                    );
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-clear-conv-sel",
                            "Clear",
                            None,
                            BtnVariant::Ghost,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_clear_sel
                                    .update(cx, |s, cx| s.clear_conv_selections(false, cx));
                            },
                        ))
                        .child(action_btn(
                            "btn-done-conv-sel",
                            "Done",
                            None,
                            BtnVariant::Ghost,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_done_sel
                                    .update(cx, |s, cx| s.clear_conv_selections(true, cx));
                            },
                        )),
                ),
        )
    } else {
        None
    };

    // Dismissible empty-folder notice
    let store_dismiss = store.clone();
    let empty_notice = if convs.is_empty() && !dismissed_notice {
        let notice_msg = if snap.conv_search.trim().is_empty() {
            "No conversations recorded for this folder yet. Click + New Conversation or start editing via MCP — file changes, plan milestones, and living context will stay organized here permanently."
        } else {
            "No conversations match your search filter."
        };
        Some(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(9.0))
                .bg(p.surface_2)
                .border_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            Icon::new(IconName::Info)
                                .size(icon_size_for_font(13.0))
                                .text_color(p.accent),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .text_color(p.text_2)
                                .child(notice_msg),
                        ),
                )
                .child(icon_btn_xs(
                    "btn-dismiss-empty-chats",
                    IconName::X,
                    p,
                    move |_, _, cx| {
                        store_dismiss.update(cx, |s, cx| {
                            s.dismissed_empty_notice = true;
                            cx.notify();
                        });
                    },
                )),
        )
    } else {
        None
    };

    // Conversation cards
    let cards: Vec<_> = convs
        .iter()
        .map(|conv| {
            let is_pinned = pinned_set.contains(&conv.id);
            let is_previewed = previewed_conv_id.as_deref() == Some(conv.id.as_str());
            let is_checked = snap.selected_convs.contains(&conv.id);
            let is_copied_resume = copied_resume_id.as_deref() == Some(conv.id.as_str());
            let menu_open = matches!(
                &open_popup,
                Some(OpenPopup::ConversationMenu { inst_id, conv_id })
                    if inst_id == &inst.id && conv_id == &conv.id
            );
            let stats = ConvContextStats::compute(inst, Some(conv), &settings);
            render_conversation_card(
                inst,
                conv,
                store,
                &brand_title,
                is_pinned,
                is_previewed,
                select_mode,
                is_checked,
                is_copied_resume,
                menu_open,
                stats,
                p,
            )
        })
        .collect();

    // Unassigned File Activity (collapsible)
    let activity_section = if !inst.history.is_empty() {
        Some(render_unassigned_activity(
            inst,
            store,
            show_file_activity,
            file_activity_anim_rev,
            file_activity_animating,
            p,
        ))
    } else {
        None
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(toolbar)
        .when_some(bulk_bar, |this, bar| this.child(bar))
        .when_some(empty_notice, |this, n| this.child(n))
        .child(div().w_full().flex().flex_col().gap(px(8.0)).children(cards))
        .when_some(activity_section, |this, sec| this.child(sec))
}

#[allow(clippy::too_many_arguments)]
fn render_conversation_card(
    inst: &InstanceView,
    conv: &ConversationItem,
    store: &Entity<AppStore>,
    brand_title: &str,
    is_pinned: bool,
    is_previewed: bool,
    select_mode: bool,
    is_checked: bool,
    is_copied_resume: bool,
    menu_open: bool,
    stats: ConvContextStats,
    p: LatchPalette,
) -> impl IntoElement {
    let cid = conv.id.clone();
    let resume_ref = conv.resume_ref();
    let title = conv.display_title().to_string();
    let folder_str = if conv.folder.is_empty() {
        inst.project_dir.clone()
    } else {
        conv.folder.clone()
    };
    let f_label = folder_label(&folder_str);
    let active_steps = conv.active_steps_count();
    let total_steps = conv.steps.len();
    let (added, removed) = conv.total_added_removed();
    let done_plan = conv.done_plan_count();
    let total_plan = conv.plan.len();
    let ts = if conv.updated_at > 0 {
        conv.updated_at
    } else {
        conv.created_at
    };
    let updated_label = format_time_short(ts);

    // Clones for handlers
    let inst_card = inst.clone();
    let conv_card = conv.clone();
    let store_card = store.clone();

    let store_chk = store.clone();
    let cid_chk = cid.clone();

    let rid_copy = resume_ref.clone();
    let store_rid = store.clone();

    let inst_id_reset = inst.id.clone();
    let cid_reset = cid.clone();
    let title_reset = title.clone();
    let store_reset = store.clone();

    let inst_id_pin = inst.id.clone();
    let cid_pin = cid.clone();
    let title_pin = title.clone();
    let store_pin = store.clone();

    let prompt_str = build_resume_prompt(brand_title, &resume_ref, &title);
    let cid_copy_prompt = cid.clone();
    let store_copy_prompt = store.clone();

    let inst_edit = inst.clone();
    let conv_edit = conv.clone();

    let inst_plan = inst.clone();
    let conv_plan = conv.clone();

    let inst_changes = inst.clone();
    let conv_changes = conv.clone();

    let store_rename = store.clone();
    let inst_id_rename = inst.id.clone();
    let cid_rename = cid.clone();

    let inst_id_arch = inst.id.clone();
    let cid_arch = cid.clone();
    let title_arch = title.clone();

    let store_menu = store.clone();
    let inst_id_menu = inst.id.clone();
    let cid_menu = cid.clone();

    let ctx_chip = context_meter_chip(
        SharedString::from(format!("btn-conv-ctx-reset-{}", cid)),
        stats,
        p,
        Some(Box::new(move |_, _, cx| {
            let store_c = store_reset.clone();
            let t = title_reset.clone();
            CoreBridge::global(cx).clone().invoke(
                "latch:reset-context-meter",
                vec![json!({ "id": inst_id_reset, "conversationId": cid_reset })],
                cx,
                move |outcome, cx| {
                    if outcome.response.ok {
                        store_c.update(cx, |s, cx| {
                            s.push_toast(
                                format!("Reset context counter for \"{t}\""),
                                ToastKind::Info,
                                cx,
                            );
                        });
                    }
                },
            );
        })),
    );

    // Inline plan preview (up to 5 items)
    let plan_inline = if !conv.plan.is_empty() {
        let shown: Vec<_> = conv
            .plan
            .iter()
            .take(5)
            .enumerate()
            .map(|(idx, m)| {
                let num = if m.id > 0 { m.id } else { (idx + 1) as u64 };
                div()
                    .flex()
                    .items_start()
                    .gap(px(7.0))
                    .text_size(gpui_kit::Rems(12.0 / 16.0))
                    .text_color(if m.completed { p.muted } else { p.text_2 })
                    .child(
                        div()
                            .mt(px(2.0))
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if m.completed {
                                p.green_border
                            } else {
                                p.border_strong
                            })
                            .bg(if m.completed {
                                p.green_soft
                            } else {
                                gpui_kit::rgba(0x00000000).into()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .text_color(p.green)
                            .when(m.completed, |this| {
                                this.child(
                                    Icon::new(IconName::Check).size(icon_size_for_font(9.5)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .when(m.completed, |this| this.line_through())
                            .child(format!("{num}. {}", m.task)),
                    )
            })
            .collect();

        Some(
            div()
                .mt(px(9.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(p.bg)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .mb(px(2.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.muted)
                                .child("PLAN CHECKLIST"),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                .text_color(p.muted)
                                .child(format!("{done_plan}/{total_plan} completed")),
                        ),
                )
                .children(shown)
                .when(total_plan > 5, |this| {
                    this.child(
                        div()
                            .mt(px(2.0))
                            .text_size(gpui_kit::Rems(11.0 / 16.0))
                            .text_color(p.muted)
                            .child(format!(
                                "+{} more milestone(s) — click Plan to view all",
                                total_plan - 5
                            )),
                    )
                }),
        )
    } else {
        None
    };

    // Overflow menu for extra actions (Preview, Edit Context, Rename, Archive, Rollback, Delete)
    let overflow_menu = if menu_open {
        let inst_prev = inst.clone();
        let conv_prev = conv.clone();
        let store_m1 = store.clone();

        let inst_m_edit = inst.clone();
        let conv_m_edit = conv.clone();
        let store_m2 = store.clone();

        let store_m_ren = store.clone();
        let inst_id_m_ren = inst.id.clone();
        let cid_m_ren = cid.clone();

        let store_m_arch = store.clone();
        let inst_id_m_arch = inst.id.clone();
        let cid_m_arch = cid.clone();
        let title_m_arch = title.clone();

        let store_m_rb = store.clone();
        let inst_id_m_rb = inst.id.clone();
        let cid_m_rb = cid.clone();
        let title_m_rb = title.clone();

        let store_m_del = store.clone();
        let inst_id_m_del = inst.id.clone();
        let cid_m_del = cid.clone();
        let title_m_del = title.clone();

        Some(
            deferred(
                div()
                    .id(SharedString::from(format!("conv-menu-pop-{}", cid)))
                    .absolute()
                    .top(px(32.0))
                    .right(px(0.0))
                    .w(px(188.0))
                    .p(px(5.0))
                    .rounded(px(9.0))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down(MouseButton::Right, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_scroll(|_, _, cx| {
                        cx.stop_propagation();
                    })
                .child(dropdown_item(
                    SharedString::from(format!("cm-preview-{}", cid)),
                    "Preview",
                    Some(IconName::Eye),
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_m1.update(cx, |s, cx| {
                            s.close_popups(cx);
                        });
                        CoreBridge::global(cx).clone().open_conversation_preview(
                            &inst_prev,
                            &conv_prev,
                            RightSubTab::Markdown,
                            false,
                            cx,
                        );
                    },
                ))
                .child(dropdown_item(
                    SharedString::from(format!("cm-edit-{}", cid)),
                    "Edit Context",
                    Some(IconName::Pencil),
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_m2.update(cx, |s, cx| {
                            s.close_popups(cx);
                        });
                        CoreBridge::global(cx).clone().open_conversation_preview(
                            &inst_m_edit,
                            &conv_m_edit,
                            RightSubTab::Markdown,
                            true,
                            cx,
                        );
                    },
                ))
                .child(dropdown_item(
                    SharedString::from(format!("cm-rename-{}", cid)),
                    "Rename",
                    Some(IconName::PencilLine),
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_m_ren.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::RenameConversation {
                                    inst_id: inst_id_m_ren.clone(),
                                    conv_id: cid_m_ren.clone(),
                                },
                                cx,
                            );
                        });
                    },
                ))
                .child(dropdown_item(
                    SharedString::from(format!("cm-archive-{}", cid)),
                    "Archive",
                    Some(IconName::Archive),
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_m_arch.update(cx, |s, cx| {
                            s.close_popups(cx);
                        });
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:archive-conversation",
                            vec![json!({ "id": inst_id_m_arch, "conversationId": cid_m_arch })],
                            Some(format!("Archived \"{title_m_arch}\"")),
                            cx,
                        );
                    },
                ))
                .child(dropdown_sep(p))
                .child(dropdown_item(
                    SharedString::from(format!("cm-rollback-{}", cid)),
                    format!("Rollback ({active_steps})"),
                    Some(IconName::Undo2),
                    true,
                    active_steps == 0,
                    p,
                    move |_, _, cx| {
                        store_m_rb.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::Confirm {
                                    title: "Rollback Entire Conversation?".to_string(),
                                    message: format!(
                                        "Undo all {active_steps} active file edit(s) made in \"{title_m_rb}\" in reverse order?"
                                    ),
                                    confirm_label: "Rollback All".to_string(),
                                    action: ConfirmAction::RollbackConversation {
                                        inst_id: inst_id_m_rb.clone(),
                                        conv_id: cid_m_rb.clone(),
                                        to_step_index: 0,
                                        title: title_m_rb.clone(),
                                    },
                                },
                                cx,
                            );
                        });
                    },
                ))
                .child(dropdown_item(
                    SharedString::from(format!("cm-delete-{}", cid)),
                    "Delete",
                    Some(IconName::Trash),
                    true,
                    false,
                    p,
                    move |_, _, cx| {
                        store_m_del.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::Confirm {
                                    title: "Delete Conversation?".to_string(),
                                    message: format!(
                                        "Permanently delete \"{title_m_del}\" and its local history? Consider Archive instead."
                                    ),
                                    confirm_label: "Delete".to_string(),
                                    action: ConfirmAction::DeleteConversation {
                                        inst_id: inst_id_m_del.clone(),
                                        conv_id: cid_m_del.clone(),
                                        title: title_m_del.clone(),
                                    },
                                },
                                cx,
                            );
                        });
                    },
                )),
            )
            .with_priority(10),
        )
    } else {
        None
    };

    div()
        .id(SharedString::from(format!("conv-card-{}", cid)))
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(10.0))
        .bg(if is_previewed { p.selected_bg } else { p.surface })
        .border_1()
        .border_color(if is_previewed {
            p.selected_border
        } else {
            p.border
        })
        .cursor_pointer()
        .hover(move |s| {
            if is_previewed {
                s.bg(p.selected_bg).border_color(p.selected_border)
            } else {
                s.bg(p.surface_hover).border_color(p.border_strong)
            }
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let in_select = store_card.read(cx).conv_select_mode;
            if in_select {
                store_card.update(cx, |s, cx| s.toggle_conv_selected(&conv_card.id, cx));
                return;
            }
            store_card.update(cx, |s, cx| {
                s.close_popups(cx);
            });
            CoreBridge::global(cx).clone().open_conversation_preview(
                &inst_card,
                &conv_card,
                RightSubTab::Markdown,
                false,
                cx,
            );
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(10.0))
                .when(select_mode, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!("chk-conv-{}", cid_chk)))
                            .mt(px(3.0))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if is_checked {
                                p.accent
                            } else {
                                p.border_strong
                            })
                            .bg(if is_checked { p.accent } else { p.input_bg })
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .text_color(p.accent_fg)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                store_chk.update(cx, |s, cx| s.toggle_conv_selected(&cid_chk, cx));
                            })
                            .when(is_checked, |c| {
                                c.child(Icon::new(IconName::Check).size(icon_size_for_font(10.5)))
                            }),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            // Top row: ID & tags on left, action buttons on right
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_wrap()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .child(resume_id_chip(
                                            SharedString::from(format!("rid-chip-{}", cid)),
                                            resume_ref.clone(),
                                            p,
                                            move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    rid_copy.clone(),
                                                ));
                                                store_rid.update(cx, |s, cx| {
                                                    s.push_toast(
                                                        format!("Copied ID {rid_copy}"),
                                                        ToastKind::Success,
                                                        cx,
                                                    );
                                                });
                                            },
                                        ))
                                        .when(is_pinned, |this| {
                                            this.child(pin_badge("Pinned Active", p))
                                        })
                                        .child(folder_tag(f_label, p)),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .max_w_full()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(5.0))
                                        .child(calm_btn(
                                            SharedString::from(format!("btn-pin-{}", cid)),
                                            if is_pinned { "Unpin" } else { "Pin" },
                                            Some(if is_pinned {
                                                IconName::PinOff
                                            } else {
                                                IconName::Pin
                                            }),
                                            if is_pinned {
                                                CalmTone::Pinned
                                            } else {
                                                CalmTone::Default
                                            },
                                            p,
                                            move |_, _, cx| {
                                                let next = !is_pinned;
                                                let store_c = store_pin.clone();
                                                let t = title_pin.clone();
                                                CoreBridge::global(cx).clone().invoke(
                                                    "latch:pin-conversation",
                                                    vec![json!({
                                                        "id": inst_id_pin,
                                                        "conversationId": cid_pin,
                                                        "pinned": next
                                                    })],
                                                    cx,
                                                    move |outcome, cx| {
                                                        if outcome.response.ok {
                                                            store_c.update(cx, |s, cx| {
                                                                s.push_toast(
                                                                    if next {
                                                                        format!("Pinned \"{t}\"")
                                                                    } else {
                                                                        format!("Unpinned \"{t}\"")
                                                                    },
                                                                    ToastKind::Info,
                                                                    cx,
                                                                );
                                                            });
                                                        }
                                                    },
                                                );
                                            },
                                        ))
                                        .child(calm_btn(
                                            SharedString::from(format!("btn-copy-resume-{}", cid)),
                                            if is_copied_resume {
                                                "Copied"
                                            } else {
                                                "Copy Resume Prompt"
                                            },
                                            Some(if is_copied_resume {
                                                IconName::Check
                                            } else {
                                                IconName::Copy
                                            }),
                                            if is_copied_resume {
                                                CalmTone::Copied
                                            } else {
                                                CalmTone::Primary
                                            },
                                            p,
                                            move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    prompt_str.clone(),
                                                ));
                                                store_copy_prompt.update(cx, |s, cx| {
                                                    s.flash_copied_resume(
                                                        cid_copy_prompt.clone(),
                                                        cx,
                                                    );
                                                    s.push_toast(
                                                        "Resume prompt copied",
                                                        ToastKind::Success,
                                                        cx,
                                                    );
                                                });
                                            },
                                        ))
                                        .child(calm_btn(
                                            SharedString::from(format!("btn-edit-ctx-{}", cid)),
                                            "Edit Context",
                                            None,
                                            CalmTone::Default,
                                            p,
                                            move |_, _, cx| {
                                                CoreBridge::global(cx).clone().open_conversation_preview(
                                                    &inst_edit,
                                                    &conv_edit,
                                                    RightSubTab::Markdown,
                                                    true,
                                                    cx,
                                                );
                                            },
                                        ))
                                        .when(total_plan > 0, |this| {
                                            this.child(calm_btn(
                                                SharedString::from(format!("btn-plan-{}", cid)),
                                                format!("Plan ({done_plan}/{total_plan})"),
                                                None,
                                                CalmTone::Default,
                                                p,
                                                move |_, _, cx| {
                                                    CoreBridge::global(cx).clone()
                                                        .open_conversation_preview(
                                                            &inst_plan,
                                                            &conv_plan,
                                                            RightSubTab::Plan,
                                                            false,
                                                            cx,
                                                        );
                                                },
                                            ))
                                        })
                                        .child(calm_btn(
                                            SharedString::from(format!("btn-changes-{}", cid)),
                                            format!("Changes ({total_steps})"),
                                            None,
                                            CalmTone::Default,
                                            p,
                                            move |_, _, cx| {
                                                CoreBridge::global(cx).clone().open_conversation_preview(
                                                    &inst_changes,
                                                    &conv_changes,
                                                    RightSubTab::Changes,
                                                    false,
                                                    cx,
                                                );
                                            },
                                        ))
                                        .child(calm_btn(
                                            SharedString::from(format!("btn-rename-{}", cid)),
                                            "Rename",
                                            None,
                                            CalmTone::Default,
                                            p,
                                            move |_, _, cx| {
                                                store_rename.update(cx, |s, cx| {
                                                    s.open_modal(
                                                        ActiveModal::RenameConversation {
                                                            inst_id: inst_id_rename.clone(),
                                                            conv_id: cid_rename.clone(),
                                                        },
                                                        cx,
                                                    );
                                                });
                                            },
                                        ))
                                        .child(calm_btn(
                                            SharedString::from(format!("btn-archive-{}", cid)),
                                            "Archive",
                                            None,
                                            CalmTone::Default,
                                            p,
                                            move |_, _, cx| {
                                                CoreBridge::global(cx).clone().invoke_toast(
                                                    "latch:archive-conversation",
                                                    vec![json!({
                                                        "id": inst_id_arch,
                                                        "conversationId": cid_arch
                                                    })],
                                                    Some(format!("Archived \"{title_arch}\"")),
                                                    cx,
                                                );
                                            },
                                        ))
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "btn-conv-more-{}",
                                                    cid
                                                )))
                                                .w(px(29.0))
                                                .h(px(29.0))
                                                .rounded(px(7.0))
                                                .bg(p.surface_2)
                                                .border_1()
                                                .border_color(if menu_open {
                                                    p.border_strong
                                                } else {
                                                    p.border
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .text_color(p.text_2)
                                                .hover(move |s| {
                                                    s.bg(p.surface_hover)
                                                        .border_color(p.border_strong)
                                                        .text_color(p.text)
                                                })
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation();
                                                })
                                                .on_click(move |_, _, cx| {
                                                    cx.stop_propagation();
                                                    store_menu.update(cx, |s, cx| {
                                                        let target = OpenPopup::ConversationMenu {
                                                            inst_id: inst_id_menu.clone(),
                                                            conv_id: cid_menu.clone(),
                                                        };
                                                        if s.open_popup.as_ref() == Some(&target) {
                                                            s.open_popup = None;
                                                        } else {
                                                            s.open_popup = Some(target);
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .child(
                                                    Icon::new(IconName::Ellipsis)
                                                        .size(icon_size_for_font(12.5)),
                                                ),
                                        )
                                        .when_some(overflow_menu, |this, menu| this.child(menu)),
                                ),
                        )
                        // Full-width title, meta & summary
                        .child(
                            div()
                                .w_full()
                                .mt(px(7.0))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w_full()
                                        .text_size(gpui_kit::Rems(13.5 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(title.clone()),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.muted)
                                        .when(resume_ref != cid, |this| {
                                            this.child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(p.surface_2)
                                                    .text_size(gpui_kit::Rems(10.5 / 16.0))
                                                    .text_color(p.text_2)
                                                    .child(cid.clone()),
                                            )
                                            .child("·")
                                        })
                                        .when_some(ctx_chip, |this, chip| {
                                            this.child(chip).child("·")
                                        })
                                        .child(format!(
                                            "{active_steps}/{total_steps} file edit{}",
                                            if total_steps == 1 { "" } else { "s" }
                                        ))
                                        .when(added > 0 || removed > 0, |this| {
                                            this.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .text_size(gpui_kit::Rems(11.0 / 16.0))
                                                    .child(
                                                        div()
                                                            .text_color(p.green)
                                                            .child(format!("+{added}")),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_color(p.red)
                                                            .child(format!("-{removed}")),
                                                    ),
                                            )
                                        })
                                        .when(total_plan > 0, |this| {
                                            this.child(format!(
                                                "· {done_plan}/{total_plan} plan steps"
                                            ))
                                        })
                                        .when(!updated_label.is_empty(), |this| {
                                            this.child("·")
                                                .child(format!("Updated {updated_label}"))
                                        }),
                                )
                                .when(!conv.summary_preview.trim().is_empty(), |this| {
                                    let preview_txt = truncate_summary(&conv.summary_preview, 280);
                                    this.child(
                                        div()
                                            .w_full()
                                            .mt(px(2.0))
                                            .text_size(gpui_kit::Rems(12.0 / 16.0))
                                            .text_color(p.text_2)
                                            .child(preview_txt),
                                    )
                                }),
                        )
                        .when_some(plan_inline, |this, pl| this.child(pl)),
                ),
        )
}

fn truncate_summary(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    let total = trimmed.chars().count();
    if total <= max_chars {
        return trimmed.to_string();
    }
    let slice: String = trimmed.chars().take(max_chars).collect();
    if let Some(pos) = slice.rfind(|c: char| c.is_whitespace()) {
        if pos > max_chars / 2 {
            return format!("{}…", slice[..pos].trim_end());
        }
    }
    format!("{}…", slice.trim_end())
}

fn render_unassigned_activity(
    inst: &InstanceView,
    store: &Entity<AppStore>,
    expanded: bool,
    anim_rev: u64,
    animating: bool,
    p: LatchPalette,
) -> impl IntoElement {
    let total = inst.history.len();
    let store_toggle = store.clone();
    let store_clear = store.clone();
    let inst_id_clear = inst.id.clone();

    let rows: Vec<_> = if expanded || animating {
        inst.history
            .iter()
            .take(60)
            .enumerate()
            .map(|(idx, h)| render_history_row(inst, h, idx, idx + 1 == total.min(60), p))
            .collect()
    } else {
        Vec::new()
    };

    div()
        .mt(px(4.0))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Unassigned File Activity"),
                        )
                        .child(count_pill(total.to_string(), p)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_btn(
                            "btn-toggle-file-activity",
                            if expanded { "Hide" } else { "Show" },
                            Some(if expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            }),
                            BtnVariant::Ghost,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_toggle.update(cx, |s, cx| {
                                    s.toggle_file_activity(cx);
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-clear-file-history",
                            "Clear",
                            None,
                            BtnVariant::DangerOutline,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                store_clear.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::Confirm {
                                            title: "Clear Unassigned File Activity?".to_string(),
                                            message: format!(
                                                "Delete all {total} unassigned file change record(s)?"
                                            ),
                                            confirm_label: "Clear".to_string(),
                                            action: ConfirmAction::ClearFileHistory {
                                                inst_id: inst_id_clear.clone(),
                                            },
                                        },
                                        cx,
                                    );
                                });
                            },
                        )),
                ),
        )
        .when(expanded || animating, |this| {
            let panel = div()
                .w_full()
                .rounded(px(10.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .overflow_hidden()
                .flex()
                .flex_col()
                .children(rows);
            if animating {
                let (from_h, to_h, from_op, to_op) = if expanded {
                    (0.0, 560.0, 0.0, 1.0)
                } else {
                    (560.0, 0.0, 1.0, 0.0)
                };
                this.child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .child(panel)
                        .with_animation(
                            SharedString::from(format!("file-activity-anim-{anim_rev}")),
                            Animation::new(Duration::from_millis(220))
                                .with_easing(ease_out_quint()),
                            move |el, delta| {
                                el.max_h(px(from_h + (to_h - from_h) * delta))
                                    .opacity(from_op + (to_op - from_op) * delta)
                            },
                        ),
                )
            } else {
                this.child(panel)
            }
        })
}

fn render_history_row(
    inst: &InstanceView,
    h: &FileHistoryEntry,
    idx: usize,
    is_last: bool,
    p: LatchPalette,
) -> impl IntoElement {
    let op = h.effective_op();
    let meta = if !h.tool.is_empty() {
        format!("{} · {}", h.tool, format_time_short(h.ts))
    } else {
        format_time_short(h.ts)
    };
    let inst_id_rev = inst.id.clone();
    let path_rev = h.path.clone();
    let path_label = h.path.clone();

    let inst_id_del = inst.id.clone();
    let entry_id_del = h.id.clone();

    div()
        .w_full()
        .px(px(13.0))
        .py(px(8.0))
        .when(!is_last, |this| this.border_b_1().border_color(p.border))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(op_pill(op, p))
                .child(
                    div()
                        .truncate()
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.text)
                        .child(path_label),
                )
                .when(!meta.is_empty(), |this| {
                    this.child(
                        div()
                            .flex_shrink_0()
                            .text_size(gpui_kit::Rems(11.0 / 16.0))
                            .text_color(p.muted)
                            .child(meta),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(
                    div()
                        .text_size(gpui_kit::Rems(11.0 / 16.0))
                        .text_color(p.green)
                        .child(format!("+{}", h.added)),
                )
                .child(
                    div()
                        .text_size(gpui_kit::Rems(11.0 / 16.0))
                        .text_color(p.red)
                        .child(format!("-{}", h.removed)),
                )
                .child(action_btn(
                    SharedString::from(format!("btn-hist-revert-{idx}")),
                    "Revert",
                    None,
                    BtnVariant::Ghost,
                    h.path.is_empty(),
                    true,
                    p,
                    move |_, _, cx| {
                        let p_clone = path_rev.clone();
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:revert-file",
                            vec![json!({ "id": inst_id_rev, "filePath": p_clone })],
                            Some(format!("Reverted {path_rev}")),
                            cx,
                        );
                    },
                ))
                .when(!entry_id_del.is_empty(), |this| {
                    this.child(icon_btn_xs(
                        SharedString::from(format!("btn-hist-del-{idx}")),
                        IconName::Trash,
                        p,
                        move |_, _, cx| {
                            CoreBridge::global(cx).clone().invoke_toast(
                                "latch:delete-history-entry",
                                vec![json!({ "id": inst_id_del, "entryId": entry_id_del })],
                                None,
                                cx,
                            );
                        },
                    ))
                }),
        )
}
