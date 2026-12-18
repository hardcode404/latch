use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    deferred, div, prelude::FluentBuilder as _, px, App, Entity, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::models::{folder_label, format_time_short, ArchivedConversation, InstanceView};
use crate::state::{
    ActiveModal, AppStore, ConfirmAction, OpenPopup, RightPreviewKind, ToastKind, WorkspaceTab,
};
use crate::theme::LatchPalette;
use crate::views::helpers::{
    action_btn, calm_btn, dropdown_item, folder_tag, icon_size_for_font, resume_id_badge_static,
    BtnVariant, CalmTone,
};

pub fn render_archive_view(
    store: &Entity<AppStore>,
    search_input: &Entity<InputState>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let total_archived = snap.archived.len();
    let q_lower = snap.archive_search.trim().to_lowercase();
    let items: Vec<ArchivedConversation> = snap
        .archived
        .iter()
        .filter(|a| a.matches_query(&q_lower))
        .cloned()
        .collect();
    let instances = snap.instances.clone();
    let select_mode = snap.archive_select_mode;
    let selected_count = snap.selected_archived.len();
    let visible_total = items.len();
    let all_selected = visible_total > 0 && selected_count >= visible_total;
    let open_popup = snap.open_popup.clone();

    let default_target = snap.default_restore_target_id();
    let bulk_target_id = snap
        .archive_bulk_target_id
        .clone()
        .filter(|id| instances.iter().any(|i| &i.id == id))
        .or_else(|| default_target.clone());
    let bulk_target_label = instance_option_label(&instances, bulk_target_id.as_deref());

    let previewed_archive_id = snap
        .right_preview
        .as_ref()
        .filter(|rp| rp.kind == RightPreviewKind::Archive)
        .map(|rp| rp.id.clone());

    // Header
    let store_sel_mode = store.clone();
    let store_back = store.clone();

    let header = div()
        .w_full()
        .px(px(20.0))
        .pt(px(16.0))
        .pb(px(14.0))
        .border_b_1()
        .border_color(p.border)
        .flex()
        .flex_col()
        .gap(px(12.0))
        .flex_shrink_0()
        .child(
            div()
                .w_full()
                .flex()
                .items_start()
                .justify_between()
                .flex_wrap()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(260.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .text_size(gpui_kit::Rems(18.0 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child("Archived Conversations"),
                                )
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded(px(999.0))
                                        .bg(p.surface_2)
                                        .border_1()
                                        .border_color(p.border)
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.text_2)
                                        .child(format!("{total_archived} archived")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(12.0 / 16.0))
                                .text_color(p.muted)
                                .child("Conversations, rollback snapshots, and checkpoints are preserved here automatically when an instance is deleted or archived manually."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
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
                            "btn-select-archive-mode",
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
                                    if s.archive_select_mode {
                                        s.clear_archive_selections(true, cx);
                                    } else {
                                        s.archive_select_mode = true;
                                        cx.notify();
                                    }
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-back-to-workspace",
                            "Back to Workspace",
                            Some(IconName::ArrowLeft),
                            BtnVariant::Secondary,
                            false,
                            false,
                            p,
                            move |_, _, cx| {
                                store_back.update(cx, |s, cx| {
                                    s.show_archive_view = false;
                                    s.open_popup = None;
                                    cx.notify();
                                });
                            },
                        )),
                ),
        )
        .when(select_mode || selected_count > 0, |this| {
            let visible_ids: Vec<String> = items.iter().map(|a| a.id.clone()).collect();
            let store_sel_all = store.clone();
            let store_bulk_drop = store.clone();
            let store_bulk_rest = store.clone();
            let store_bulk_del = store.clone();
            let store_clr = store.clone();
            let store_done = store.clone();
            let bulk_menu_open = open_popup == Some(OpenPopup::ArchiveBulkTargetMenu);
            let target_for_restore = bulk_target_id.clone();

            let insts_bulk_menu = instances.clone();
            let store_pick_bulk = store.clone();

            this.child(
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
                                "btn-select-all-archive",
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
                                        if !ids.is_empty() && s.selected_archived.len() >= ids.len()
                                        {
                                            s.selected_archived.clear();
                                        } else {
                                            for id in ids {
                                                s.selected_archived.insert(id);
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
                            .child(render_instance_picker(
                                "btn-bulk-arch-target",
                                "pop-bulk-arch-target",
                                bulk_target_label,
                                &insts_bulk_menu,
                                bulk_menu_open,
                                p,
                                move |_, _, cx| {
                                    store_bulk_drop.update(cx, |s, cx| {
                                        if s.open_popup == Some(OpenPopup::ArchiveBulkTargetMenu) {
                                            s.open_popup = None;
                                        } else {
                                            s.open_popup = Some(OpenPopup::ArchiveBulkTargetMenu);
                                        }
                                        cx.notify();
                                    });
                                },
                                move |picked_id, cx| {
                                    store_pick_bulk.update(cx, |s, cx| {
                                        s.archive_bulk_target_id = Some(picked_id);
                                        s.open_popup = None;
                                        cx.notify();
                                    });
                                },
                            ))
                            .child(action_btn(
                                "btn-bulk-restore-archive",
                                "Restore Selected",
                                Some(IconName::ArchiveRestore),
                                BtnVariant::Primary,
                                selected_count == 0 || target_for_restore.is_none(),
                                true,
                                p,
                                move |_, _, cx| {
                                    let Some(target_id) = target_for_restore.clone() else {
                                        return;
                                    };
                                    let ids: Vec<String> = store_bulk_rest
                                        .read(cx)
                                        .selected_archived
                                        .iter()
                                        .cloned()
                                        .collect();
                                    if ids.is_empty() {
                                        return;
                                    }
                                    let n = ids.len();
                                    let st_c = store_bulk_rest.clone();
                                    CoreBridge::global(cx).clone().invoke(
                                        "latch:bulk-restore-archived",
                                        vec![json!({
                                            "archiveIds": ids,
                                            "targetInstanceId": target_id,
                                            "addFolder": true
                                        })],
                                        cx,
                                        move |outcome, cx| {
                                            st_c.update(cx, |s, cx| {
                                                s.clear_archive_selections(true, cx);
                                                if outcome.response.ok {
                                                    s.push_toast(
                                                        format!("Restored {n} conversation(s)"),
                                                        ToastKind::Success,
                                                        cx,
                                                    );
                                                } else {
                                                    s.push_toast(
                                                        "Bulk restore failed",
                                                        ToastKind::Error,
                                                        cx,
                                                    );
                                                }
                                            });
                                            CoreBridge::global(cx)
                                                .clone()
                                                .refresh_archived_list(cx);
                                        },
                                    );
                                },
                            ))
                            .child(action_btn(
                                "btn-bulk-delete-archive",
                                "Delete Selected",
                                Some(IconName::Trash),
                                BtnVariant::DangerOutline,
                                selected_count == 0,
                                true,
                                p,
                                move |_, _, cx| {
                                    let ids: Vec<String> = store_bulk_del
                                        .read(cx)
                                        .selected_archived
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
                                                title: format!("Delete {n} Archived Chat(s)?"),
                                                message: format!(
                                                    "Permanently delete {n} archived conversation(s) and their snapshots?"
                                                ),
                                                confirm_label: "Delete".to_string(),
                                                action: ConfirmAction::BulkDeleteArchived {
                                                    archive_ids: ids,
                                                },
                                            },
                                            cx,
                                        );
                                    });
                                },
                            ))
                            .child(action_btn(
                                "btn-clear-archive-sel",
                                "Clear",
                                None,
                                BtnVariant::Ghost,
                                false,
                                true,
                                p,
                                move |_, _, cx| {
                                    store_clr
                                        .update(cx, |s, cx| s.clear_archive_selections(false, cx));
                                },
                            ))
                            .child(action_btn(
                                "btn-done-archive-sel",
                                "Done",
                                None,
                                BtnVariant::Ghost,
                                false,
                                true,
                                p,
                                move |_, _, cx| {
                                    store_done
                                        .update(cx, |s, cx| s.clear_archive_selections(true, cx));
                                },
                            )),
                    ),
            )
        });

    let list_body: gpui_kit::AnyElement = if items.is_empty() {
        let msg = if total_archived == 0 {
            "No archived conversations yet. Deleting an instance or archiving a chat preserves its context & rollback snapshots here automatically."
        } else {
            "No archived conversations match your search."
        };
        div()
            .w_full()
            .px(px(18.0))
            .py(px(28.0))
            .rounded(px(10.0))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .text_center()
            .text_size(gpui_kit::Rems(12.5 / 16.0))
            .text_color(p.muted)
            .child(msg)
            .into_any_element()
    } else {
        let cards: Vec<_> = items
            .iter()
            .map(|item| {
                let is_checked = snap.selected_archived.contains(&item.id);
                let is_previewed = previewed_archive_id.as_deref() == Some(item.id.as_str());
                let card_target = snap
                    .archive_card_targets
                    .get(&item.id)
                    .cloned()
                    .filter(|id| instances.iter().any(|i| &i.id == id))
                    .or_else(|| default_target.clone());
                let add_folder = *snap.archive_card_add_folder.get(&item.id).unwrap_or(&true);
                let card_menu_open = matches!(
                    &open_popup,
                    Some(OpenPopup::ArchiveCardTargetMenu { archive_id }) if archive_id == &item.id
                );
                render_archive_card(
                    item,
                    &instances,
                    card_target,
                    add_folder,
                    select_mode,
                    is_checked,
                    is_previewed,
                    card_menu_open,
                    store,
                    p,
                )
            })
            .collect();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(cards)
            .into_any_element()
    };

    div()
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(
            div()
                .id("archive-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .px(px(20.0))
                .py(px(16.0))
                .child(list_body),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_archive_card(
    item: &ArchivedConversation,
    instances: &[InstanceView],
    target_id: Option<String>,
    add_folder: bool,
    select_mode: bool,
    is_checked: bool,
    is_previewed: bool,
    menu_open: bool,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    let aid = item.id.clone();
    let rid = item.resume_ref();
    let title = item.display_title().to_string();
    let source = if item.source_instance_name.is_empty() {
        "Deleted Instance".to_string()
    } else {
        item.source_instance_name.clone()
    };
    let cp_count = item.checkpoint_count.max(item.checkpoints.len());
    let summary = item.summary_preview().trim().to_string();
    let target_label = instance_option_label(instances, target_id.as_deref());

    let item_card = item.clone();
    let item_prev = item.clone();
    let store_card = store.clone();
    let store_chk = store.clone();
    let aid_chk = aid.clone();

    let store_del = store.clone();
    let aid_del = aid.clone();
    let title_del = title.clone();

    let store_add_f = store.clone();
    let aid_add_f = aid.clone();

    let store_drop = store.clone();
    let aid_drop = aid.clone();
    let store_pick = store.clone();
    let aid_pick = aid.clone();

    let store_rest = store.clone();
    let aid_rest = aid.clone();
    let title_rest = title.clone();
    let target_rest = target_id.clone();

    div()
        .id(SharedString::from(format!("arch-card-{aid}")))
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
            if store_card.read(cx).archive_select_mode {
                store_card.update(cx, |s, cx| s.toggle_archived_selected(&item_card.id, cx));
                return;
            }
            CoreBridge::global(cx)
                .clone()
                .open_archive_preview(&item_card, cx);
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
                            .id(SharedString::from(format!("chk-arch-{aid_chk}")))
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
                                store_chk
                                    .update(cx, |s, cx| s.toggle_archived_selected(&aid_chk, cx));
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
                            div()
                                .w_full()
                                .flex()
                                .items_start()
                                .justify_between()
                                .flex_wrap()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(220.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_wrap()
                                                .gap(px(7.0))
                                                .when(!rid.is_empty(), |this| {
                                                    this.child(resume_id_badge_static(rid, p))
                                                })
                                                .child(
                                                    div()
                                                        .text_size(gpui_kit::Rems(13.0 / 16.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(p.text)
                                                        .child(title),
                                                )
                                                .child(folder_tag(folder_label(&item.folder), p)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_wrap()
                                                .gap(px(6.0))
                                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                                .text_color(p.muted)
                                                .child(format!("From: {source}"))
                                                .child("·")
                                                .child(format!(
                                                    "{cp_count} checkpoint{}",
                                                    if cp_count == 1 { "" } else { "s" }
                                                ))
                                                .child("·")
                                                .child(format!(
                                                    "Archived {}",
                                                    format_time_short(item.archived_at)
                                                )),
                                        )
                                        .when(!summary.is_empty(), |this| {
                                            let preview_txt: String =
                                                summary.chars().take(220).collect();
                                            this.child(
                                                div()
                                                    .mt(px(2.0))
                                                    .text_size(gpui_kit::Rems(12.0 / 16.0))
                                                    .text_color(p.text_2)
                                                    .child(preview_txt),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .flex_shrink_0()
                                        .child(calm_btn(
                                            SharedString::from(format!("btn-arch-prev-{aid}")),
                                            "Preview MD",
                                            None,
                                            CalmTone::Default,
                                            p,
                                            move |_, _, cx| {
                                                CoreBridge::global(cx)
                                                    .clone()
                                                    .open_archive_preview(&item_prev, cx);
                                            },
                                        ))
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "btn-arch-del-{aid}"
                                                )))
                                                .w(px(29.0))
                                                .h(px(29.0))
                                                .rounded(px(7.0))
                                                .bg(p.surface_2)
                                                .border_1()
                                                .border_color(p.border)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .text_color(p.muted)
                                                .hover(move |s| {
                                                    s.bg(p.red_soft)
                                                        .border_color(p.red_border)
                                                        .text_color(p.red)
                                                })
                                                .on_click(move |_, _, cx| {
                                                    cx.stop_propagation();
                                                    store_del.update(cx, |s, cx| {
                                                        s.open_modal(
                                                            ActiveModal::Confirm {
                                                                title: "Delete Archived Conversation?".to_string(),
                                                                message: format!(
                                                                    "Permanently remove \"{title_del}\" and its archived snapshots?"
                                                                ),
                                                                confirm_label: "Delete".to_string(),
                                                                action: ConfirmAction::DeleteArchived {
                                                                    archive_id: aid_del.clone(),
                                                                    title: title_del.clone(),
                                                                },
                                                            },
                                                            cx,
                                                        );
                                                    });
                                                })
                                                .child(
                                                    Icon::new(IconName::Trash)
                                                        .size(icon_size_for_font(12.0)),
                                                ),
                                        ),
                                ),
                        )
                        // Bottom restore bar
                        .child(
                            div()
                                .mt(px(10.0))
                                .pt(px(10.0))
                                .border_t_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_wrap()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "chk-arch-folder-{aid}"
                                        )))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .cursor_pointer()
                                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                                        .text_color(p.text_2)
                                        .hover(move |s| s.text_color(p.text))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            store_add_f.update(cx, |s, cx| {
                                                let cur = *s
                                                    .archive_card_add_folder
                                                    .get(&aid_add_f)
                                                    .unwrap_or(&true);
                                                s.archive_card_add_folder
                                                    .insert(aid_add_f.clone(), !cur);
                                                cx.notify();
                                            });
                                        })
                                        .child(
                                            div()
                                                .w(px(15.0))
                                                .h(px(15.0))
                                                .rounded(px(4.0))
                                                .border_1()
                                                .border_color(if add_folder {
                                                    p.accent
                                                } else {
                                                    p.border_strong
                                                })
                                                .bg(if add_folder {
                                                    p.accent
                                                } else {
                                                    p.input_bg
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_color(p.accent_fg)
                                                .when(add_folder, |c| {
                                                    c.child(
                                                        Icon::new(IconName::Check)
                                                            .size(icon_size_for_font(10.0)),
                                                    )
                                                }),
                                        )
                                        .child("Attach original folder if missing"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(render_instance_picker(
                                            SharedString::from(format!("btn-arch-target-{aid}")),
                                            SharedString::from(format!("pop-arch-target-{aid}")),
                                            target_label,
                                            instances,
                                            menu_open,
                                            p,
                                            move |_, _, cx| {
                                                store_drop.update(cx, |s, cx| {
                                                    let target_pop =
                                                        OpenPopup::ArchiveCardTargetMenu {
                                                            archive_id: aid_drop.clone(),
                                                        };
                                                    if s.open_popup.as_ref() == Some(&target_pop) {
                                                        s.open_popup = None;
                                                    } else {
                                                        s.open_popup = Some(target_pop);
                                                    }
                                                    cx.notify();
                                                });
                                            },
                                            move |picked_id, cx| {
                                                store_pick.update(cx, |s, cx| {
                                                    s.archive_card_targets
                                                        .insert(aid_pick.clone(), picked_id);
                                                    s.open_popup = None;
                                                    cx.notify();
                                                });
                                            },
                                        ))
                                        .child(action_btn(
                                            SharedString::from(format!("btn-arch-restore-{aid}")),
                                            "Restore",
                                            Some(IconName::ArchiveRestore),
                                            BtnVariant::Primary,
                                            target_rest.is_none(),
                                            true,
                                            p,
                                            move |_, _, cx| {
                                                let Some(tid) = target_rest.clone() else {
                                                    return;
                                                };
                                                let st_c = store_rest.clone();
                                                let aid_c = aid_rest.clone();
                                                let tid_c = tid.clone();
                                                let t_lbl = title_rest.clone();
                                                CoreBridge::global(cx).clone().invoke(
                                                    "latch:restore-archived-conversation",
                                                    vec![json!({
                                                        "archiveId": aid_c,
                                                        "targetInstanceId": tid,
                                                        "addFolder": add_folder
                                                    })],
                                                    cx,
                                                    move |outcome, cx| {
                                                        if outcome.response.ok {
                                                            st_c.update(cx, |s, cx| {
                                                                s.selected_archived.remove(&aid_c);
                                                                s.selected_instance_id = Some(tid_c);
                                                                s.show_archive_view = false;
                                                                s.active_tab =
                                                                    WorkspaceTab::Conversations;
                                                                s.push_toast(
                                                                    format!("Restored \"{t_lbl}\""),
                                                                    ToastKind::Success,
                                                                    cx,
                                                                );
                                                            });
                                                            CoreBridge::global(cx)
                                                                .clone()
                                                                .refresh_archived_list(cx);
                                                        } else {
                                                            let err = outcome
                                                                .response
                                                                .error
                                                                .unwrap_or_else(|| {
                                                                    "Restore failed".to_string()
                                                                });
                                                            st_c.update(cx, |s, cx| {
                                                                s.push_toast(
                                                                    err,
                                                                    ToastKind::Error,
                                                                    cx,
                                                                );
                                                            });
                                                        }
                                                    },
                                                );
                                            },
                                        )),
                                ),
                        ),
                ),
        )
}

fn instance_option_label(instances: &[InstanceView], target_id: Option<&str>) -> String {
    if instances.is_empty() {
        return "Create an instance first".to_string();
    }
    if let Some(tid) = target_id {
        if let Some(inst) = instances.iter().find(|i| i.id == tid) {
            return format!("{} (:{} )", inst.name, inst.port).replace(" )", ")");
        }
    }
    let first = &instances[0];
    format!("{} (:{})", first.name, first.port)
}

#[allow(clippy::too_many_arguments)]
fn render_instance_picker(
    btn_id: impl Into<gpui_kit::ElementId>,
    pop_id: impl Into<gpui_kit::ElementId>,
    label: String,
    instances: &[InstanceView],
    is_open: bool,
    p: LatchPalette,
    on_toggle: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static,
    on_pick: impl Fn(String, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let disabled = instances.is_empty();
    let pop_id_el = pop_id.into();

    div()
        .relative()
        .child(
            div()
                .id(btn_id)
                .w(px(205.0))
                .h(px(27.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .bg(p.input_bg)
                .border_1()
                .border_color(if is_open {
                    p.border_strong
                } else {
                    p.border
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .text_size(gpui_kit::Rems(12.0 / 16.0))
                .text_color(if disabled { p.muted } else { p.text })
                .when(disabled, |this| this.opacity(0.55))
                .when(!disabled, |this| {
                    this.cursor_pointer()
                        .hover(move |s| s.border_color(p.border_strong))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(move |ev, window, cx| {
                            cx.stop_propagation();
                            on_toggle(ev, window, cx);
                        })
                })
                .child(div().truncate().flex_1().child(label))
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(icon_size_for_font(11.5))
                        .text_color(p.muted),
                ),
        )
        .when(is_open && !disabled, |this| {
            let items: Vec<_> = instances
                .iter()
                .enumerate()
                .map(|(i, inst)| {
                    let pick = on_pick.clone();
                    let id_pick = inst.id.clone();
                    dropdown_item(
                        SharedString::from(format!("arch-inst-opt-{i}-{}", inst.id)),
                        format!("{} (:{})", inst.name, inst.port),
                        None,
                        false,
                        false,
                        p,
                        move |_, _, cx| {
                            pick(id_pick.clone(), cx);
                        },
                    )
                })
                .collect();
            this.child(
                deferred(
                    div()
                        .id(pop_id_el)
                        .absolute()
                        .bottom(px(31.0))
                        .right(px(0.0))
                        .w(px(220.0))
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
                        .children(items),
                )
                .with_priority(10),
            )
        })
}
