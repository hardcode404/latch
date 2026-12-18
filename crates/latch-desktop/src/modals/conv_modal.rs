use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{div, prelude::FluentBuilder as _, px, App, Entity, IntoElement, ParentElement, Styled};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::modals::ui::{
    form_label, modal_card_frame, modal_footer_bar, modal_header_bar, modal_select_dropdown,
};
use crate::modals::ModalHost;
use crate::state::models::folder_label;
use crate::state::{AppStore, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, BtnVariant};

#[allow(clippy::too_many_arguments)]
pub fn render_conv_modal(
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    inst_id: String,
    rename_conv_id: Option<String>,
    title_input: &Entity<InputState>,
    selected_folder: &str,
    dropdown_open: bool,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let is_rename = rename_conv_id.is_some();
    let header_title = if is_rename {
        "Rename Conversation"
    } else {
        "New Conversation"
    };

    let folders = store
        .read(cx)
        .instance_by_id(&inst_id)
        .map(|i| i.sorted_folders().ordered)
        .unwrap_or_default();

    let mut options: Vec<(String, String)> = vec![(
        "all".to_string(),
        "All Folders in this Instance".to_string(),
    )];
    for f in &folders {
        options.push((f.clone(), format!("{} — {f}", folder_label(f))));
    }

    let current_label = if selected_folder.is_empty() || selected_folder.eq_ignore_ascii_case("all")
    {
        "All Folders in this Instance".to_string()
    } else {
        format!("{} — {selected_folder}", folder_label(selected_folder))
    };

    let st_x = store.clone();
    let st_cancel = store.clone();
    let st_save = store.clone();
    let title_save = title_input.clone();
    let folder_save = selected_folder.to_string();
    let host_tog = host.clone();
    let host_pick = host.clone();

    modal_card_frame(450.0, p)
        .child(modal_header_bar(header_title, None, p, move |_, _, cx| {
            st_x.update(cx, |s, cx| {
                s.close_modal(cx);
            });
        }))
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
                        .child(form_label("Conversation Title", p))
                        .child(Input::new(title_input).h(px(32.0))),
                )
                .when(!is_rename, |this| {
                    this.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(form_label("Workspace Folder", p))
                            .child(modal_select_dropdown(
                                "btn-conv-modal-folder",
                                "pop-conv-modal-folder",
                                current_label,
                                options,
                                dropdown_open,
                                false,
                                p,
                                move |_, _, cx| {
                                    host_tog.update(cx, |h, cx| {
                                        h.open_dropdown = if h.open_dropdown.as_deref()
                                            == Some("conv-folder")
                                        {
                                            None
                                        } else {
                                            Some("conv-folder".to_string())
                                        };
                                        cx.notify();
                                    });
                                },
                                move |val, _, cx| {
                                    host_pick.update(cx, |h, cx| {
                                        h.conv_folder = val;
                                        h.open_dropdown = None;
                                        cx.notify();
                                    });
                                },
                            )),
                    )
                }),
        )
        .child(
            modal_footer_bar(p)
                .child(action_btn(
                    "btn-cancel-conv-modal",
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
                    "btn-save-conv-modal",
                    if is_rename { "Save" } else { "Create" },
                    None,
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        let title_val = title_save.read(cx).value().trim().to_string();
                        if let Some(cid) = rename_conv_id.clone() {
                            if title_val.is_empty() {
                                st_save.update(cx, |s, cx| {
                                    s.push_toast(
                                        "Conversation title cannot be empty",
                                        ToastKind::Error,
                                        cx,
                                    );
                                });
                                return;
                            }
                            let st_cb = st_save.clone();
                            CoreBridge::global(cx).clone().invoke(
                                "latch:rename-conversation",
                                vec![json!({
                                    "id": inst_id,
                                    "conversationId": cid,
                                    "title": title_val
                                })],
                                cx,
                                move |outcome, cx| {
                                    st_cb.update(cx, |s, cx| {
                                        if outcome.response.ok {
                                            s.close_modal(cx);
                                            s.push_toast(
                                                "Conversation renamed",
                                                ToastKind::Success,
                                                cx,
                                            );
                                        } else {
                                            s.push_toast("Rename failed", ToastKind::Error, cx);
                                        }
                                    });
                                },
                            );
                        } else {
                            let st_cb = st_save.clone();
                            CoreBridge::global(cx).clone().invoke(
                                "latch:create-conversation",
                                vec![json!({
                                    "id": inst_id,
                                    "title": title_val,
                                    "folder": folder_save
                                })],
                                cx,
                                move |outcome, cx| {
                                    st_cb.update(cx, |s, cx| {
                                        if outcome.response.ok {
                                            s.close_modal(cx);
                                            s.push_toast(
                                                "Conversation created",
                                                ToastKind::Success,
                                                cx,
                                            );
                                        } else {
                                            let err = outcome
                                                .response
                                                .error
                                                .unwrap_or_else(|| "Create failed".to_string());
                                            s.push_toast(err, ToastKind::Error, cx);
                                        }
                                    });
                                },
                            );
                        }
                    },
                )),
        )
}
