use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, App, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::modals::ui::{
    form_hint, form_label, modal_card_frame, modal_footer_bar, modal_header_bar,
};
use crate::modals::ModalHost;
use crate::state::models::folder_label;
use crate::state::{AppStore, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, count_pill, icon_btn_xs, icon_size_for_font, BtnVariant};

pub fn render_create_instance_modal(
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    name_input: &Entity<InputState>,
    folders: &[String],
    p: LatchPalette,
) -> impl IntoElement {
    let st_x = store.clone();
    let st_cancel = store.clone();
    let host_add = host.clone();
    let host_sub = host.clone();
    let st_sub = store.clone();
    let name_sub = name_input.clone();
    let folders_sub = folders.to_vec();
    let folder_count = folders.len();

    let folder_rows: Vec<_> = folders
        .iter()
        .enumerate()
        .map(|(idx, f)| {
            let h_rm = host.clone();
            let lbl = folder_label(f);
            let full = f.clone();
            div()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .when(idx + 1 < folder_count, |this| {
                    this.border_b_1().border_color(p.border)
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::Folder)
                                .size(icon_size_for_font(12.5))
                                .text_color(p.accent),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text)
                                        .child(lbl),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(gpui_kit::Rems(11.0 / 16.0))
                                        .text_color(p.muted)
                                        .child(full),
                                ),
                        ),
                )
                .child(icon_btn_xs(
                    SharedString::from(format!("btn-rm-create-folder-{idx}")),
                    IconName::X,
                    p,
                    move |_, _, cx| {
                        h_rm.update(cx, |h, cx| {
                            if idx < h.create_inst_folders.len() {
                                h.create_inst_folders.remove(idx);
                                cx.notify();
                            }
                        });
                    },
                ))
        })
        .collect();

    modal_card_frame(490.0, p)
        .child(modal_header_bar(
            "Create New Instance",
            None,
            p,
            move |_, _, cx| {
                st_x.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        ))
        .child(
            div()
                .px(px(20.0))
                .py(px(16.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(form_label("Instance Name", p))
                                .child(
                                    div()
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.muted)
                                        .child("(optional)"),
                                ),
                        )
                        .child(Input::new(name_input).h(px(32.0))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(form_label("Attached Folders", p))
                                        .child(count_pill(folder_count.to_string(), p)),
                                )
                                .child(action_btn(
                                    "btn-create-inst-add-folder",
                                    "Add Folder(s)",
                                    Some(IconName::Plus),
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        let h = host_add.clone();
                                        CoreBridge::global(cx).clone().pick_folders_async(
                                            cx,
                                            move |picked, cx| {
                                                if picked.is_empty() {
                                                    return;
                                                }
                                                h.update(cx, |m, cx| {
                                                    for path in picked {
                                                        if !m.create_inst_folders.iter().any(|x| {
                                                            x.eq_ignore_ascii_case(&path)
                                                        }) {
                                                            m.create_inst_folders.push(path);
                                                        }
                                                    }
                                                    cx.notify();
                                                });
                                            },
                                        );
                                    },
                                )),
                        )
                        .child(
                            div()
                                .id("create-inst-folders-list")
                                .w_full()
                                .max_h(px(180.0))
                                .overflow_y_scrollbar()
                                .rounded(px(8.0))
                                .bg(p.bg)
                                .border_1()
                                .border_color(p.border)
                                .flex()
                                .flex_col()
                                .when(folder_rows.is_empty(), |this| {
                                    this.px(px(12.0))
                                        .py(px(18.0))
                                        .text_center()
                                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                                        .text_color(p.muted)
                                        .child("No folders attached yet. Click + Add Folder(s) to select one or more project directories.")
                                })
                                .children(folder_rows),
                        )
                        .child(form_hint(
                            "All attached folders stay active simultaneously in MCP. The first folder is used as the default name if left blank.",
                            p,
                        )),
                ),
        )
        .child(
            modal_footer_bar(p)
                .child(action_btn(
                    "btn-cancel-create-inst",
                    "Cancel",
                    None,
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        st_cancel.update(cx, |s, cx| {
                            s.close_modal(cx);
                        });
                    },
                ))
                .child(action_btn(
                    "btn-submit-create-inst",
                    "Create Instance",
                    None,
                    BtnVariant::Primary,
                    folder_count == 0,
                    false,
                    p,
                    move |_, _, cx| {
                        if folders_sub.is_empty() {
                            return;
                        }
                        let name = name_sub.read(cx).value().trim().to_string();
                        let st_cb = st_sub.clone();
                        let h_cb = host_sub.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:add-instance",
                            vec![json!({
                                "name": name,
                                "folders": folders_sub,
                                "autoStart": true
                            })],
                            cx,
                            move |outcome, cx| {
                                if outcome.response.ok {
                                    let new_id = outcome
                                        .response
                                        .result
                                        .as_ref()
                                        .and_then(|v| v.get("id"))
                                        .and_then(serde_json::Value::as_str)
                                        .map(String::from);
                                    h_cb.update(cx, |m, _| m.create_inst_folders.clear());
                                    st_cb.update(cx, |s, cx| {
                                        s.close_modal(cx);
                                        if let Some(nid) = new_id {
                                            s.select_instance(nid, cx);
                                        }
                                        s.push_toast("Instance created", ToastKind::Success, cx);
                                    });
                                } else {
                                    let err = outcome
                                        .response
                                        .error
                                        .unwrap_or_else(|| "Failed to create instance".to_string());
                                    st_cb.update(cx, |s, cx| {
                                        s.push_toast(err, ToastKind::Error, cx);
                                    });
                                }
                            },
                        );
                    },
                )),
        )
}

pub fn render_rename_instance_modal(
    store: &Entity<AppStore>,
    inst_id: String,
    name_input: &Entity<InputState>,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let hint = store
        .read(cx)
        .instance_by_id(&inst_id)
        .map(|i| i.project_dir.clone())
        .unwrap_or_default();

    let st_x = store.clone();
    let st_cancel = store.clone();
    let st_save = store.clone();
    let name_save = name_input.clone();

    modal_card_frame(440.0, p)
        .child(modal_header_bar(
            "Rename Instance",
            None,
            p,
            move |_, _, cx| {
                st_x.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        ))
        .child(
            div()
                .px(px(20.0))
                .py(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(form_label("Instance Name", p))
                .child(Input::new(name_input).h(px(32.0)))
                .when(!hint.is_empty(), |this| this.child(form_hint(hint, p))),
        )
        .child(
            modal_footer_bar(p)
                .child(action_btn(
                    "btn-cancel-rename-inst",
                    "Cancel",
                    None,
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        st_cancel.update(cx, |s, cx| {
                            s.close_modal(cx);
                        });
                    },
                ))
                .child(action_btn(
                    "btn-save-rename-inst",
                    "Save Name",
                    None,
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        let new_name = name_save.read(cx).value().trim().to_string();
                        if new_name.is_empty() {
                            st_save.update(cx, |s, cx| {
                                s.push_toast("Instance name cannot be empty", ToastKind::Error, cx);
                            });
                            return;
                        }
                        let st_cb = st_save.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:rename-instance",
                            vec![json!({ "id": inst_id, "name": new_name })],
                            cx,
                            move |outcome, cx| {
                                st_cb.update(cx, |s, cx| {
                                    if outcome.response.ok {
                                        s.close_modal(cx);
                                        s.push_toast("Instance renamed", ToastKind::Success, cx);
                                    } else {
                                        let err = outcome
                                            .response
                                            .error
                                            .unwrap_or_else(|| "Rename failed".to_string());
                                        s.push_toast(err, ToastKind::Error, cx);
                                    }
                                });
                            },
                        );
                    },
                )),
        )
}

pub fn render_delete_instance_modal(
    store: &Entity<AppStore>,
    inst_id: String,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let (name, path) = store
        .read(cx)
        .instance_by_id(&inst_id)
        .map(|i| (i.name.clone(), i.project_dir.clone()))
        .unwrap_or_else(|| ("this instance".to_string(), String::new()));

    let st_x = store.clone();
    let st_cancel = store.clone();
    let st_del = store.clone();

    modal_card_frame(450.0, p)
        .child(modal_header_bar(
            "Delete Instance?",
            None,
            p,
            move |_, _, cx| {
                st_x.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        ))
        .child(
            div()
                .px(px(20.0))
                .py(px(16.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(gpui_kit::Rems(13.0 / 16.0))
                        .text_color(p.text)
                        .child(format!("Remove \"{name}\" from active instances?")),
                )
                .when(!path.is_empty(), |this| {
                    this.child(div().text_size(gpui_kit::Rems(11.5 / 16.0)).text_color(p.muted).child(path))
                })
                .child(
                    div()
                        .p(px(11.0))
                        .rounded(px(8.0))
                        .bg(p.accent_soft)
                        .border_1()
                        .border_color(p.accent_border)
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.text_2)
                        .child("All conversations, rollback snapshots, and saved context checkpoints will be automatically archived and can be restored into another instance later."),
                ),
        )
        .child(
            modal_footer_bar(p)
                .child(action_btn(
                    "btn-cancel-delete-inst",
                    "Cancel",
                    None,
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        st_cancel.update(cx, |s, cx| {
                            s.close_modal(cx);
                        });
                    },
                ))
                .child(action_btn(
                    "btn-confirm-delete-inst",
                    "Delete & Archive Chats",
                    Some(IconName::Trash),
                    BtnVariant::Danger,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        let st_cb = st_del.clone();
                        st_cb.update(cx, |s, cx| {
                            s.close_modal(cx);
                        });
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:delete-instance",
                            vec![serde_json::Value::String(inst_id.clone())],
                            Some(format!("Deleted \"{name}\" (chats archived)")),
                            cx,
                        );
                    },
                )),
        )
}
