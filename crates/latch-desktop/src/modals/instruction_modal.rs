use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::{div, px, App, Entity, IntoElement, ParentElement, Styled};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::modals::ui::{
    form_checkbox_row, form_label, modal_card_frame, modal_footer_bar, modal_header_bar,
    modal_select_dropdown,
};
use crate::modals::ModalHost;
use crate::state::models::folder_label;
use crate::state::{AppStore, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, BtnVariant};

#[allow(clippy::too_many_arguments)]
pub fn render_instruction_modal(
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    inst_id: String,
    instr_id: Option<String>,
    title_input: &Entity<InputState>,
    content_input: &Entity<TextareaState>,
    target_folder: &str,
    enabled: bool,
    dropdown_open: bool,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let is_edit = instr_id.is_some();
    let header_title = if is_edit {
        "Edit Instance Instruction"
    } else {
        "Add Instance Instruction"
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

    let current_label = if target_folder.is_empty() || target_folder.eq_ignore_ascii_case("all") {
        "All Folders in this Instance".to_string()
    } else {
        format!("{} — {target_folder}", folder_label(target_folder))
    };

    let st_x = store.clone();
    let st_cancel = store.clone();
    let st_save = store.clone();
    let host_tog = host.clone();
    let host_pick = host.clone();
    let host_en = host.clone();
    let title_save = title_input.clone();
    let content_save = content_input.clone();
    let folder_save = target_folder.to_string();

    modal_card_frame(640.0, p)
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
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(form_label("Title", p))
                                .child(Input::new(title_input).h(px(32.0))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(form_label("Target Folder", p))
                                .child(modal_select_dropdown(
                                    "btn-instr-modal-folder",
                                    "pop-instr-modal-folder",
                                    current_label,
                                    options,
                                    dropdown_open,
                                    false,
                                    p,
                                    move |_, _, cx| {
                                        host_tog.update(cx, |h, cx| {
                                            h.open_dropdown = if h.open_dropdown.as_deref()
                                                == Some("instr-folder")
                                            {
                                                None
                                            } else {
                                                Some("instr-folder".to_string())
                                            };
                                            cx.notify();
                                        });
                                    },
                                    move |val, _, cx| {
                                        host_pick.update(cx, |h, cx| {
                                            h.instr_folder = val;
                                            h.open_dropdown = None;
                                            cx.notify();
                                        });
                                    },
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(form_label("System Instruction (Markdown)", p))
                        .child(
                            div()
                                .w_full()
                                .h(px(220.0))
                                .rounded(px(8.0))
                                .bg(p.input_bg)
                                .border_1()
                                .border_color(p.border_strong)
                                .overflow_hidden()
                                .child(
                                    Textarea::new(content_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .size_full()
                                        .p(px(10.0))
                                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                                        .text_color(p.text),
                                ),
                        ),
                )
                .child(form_checkbox_row(
                    "chk-instr-modal-enabled",
                    "Enabled (inject into MCP instructions)",
                    enabled,
                    p,
                    move |_, _, cx| {
                        host_en.update(cx, |h, cx| {
                            h.instr_enabled = !h.instr_enabled;
                            cx.notify();
                        });
                    },
                )),
        )
        .child(
            modal_footer_bar(p)
                .child(action_btn(
                    "btn-cancel-instr-modal",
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
                    "btn-save-instr-modal",
                    "Save Instruction",
                    None,
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        let title_val = title_save.read(cx).value().trim().to_string();
                        let content_val = content_save.read(cx).value().to_string();
                        if content_val.trim().is_empty() {
                            st_save.update(cx, |s, cx| {
                                s.push_toast(
                                    "Instruction content cannot be empty",
                                    ToastKind::Error,
                                    cx,
                                );
                            });
                            return;
                        }
                        let final_title = if title_val.is_empty() {
                            "Custom Instruction".to_string()
                        } else {
                            title_val
                        };
                        let item_payload = json!({
                            "id": instr_id.clone().unwrap_or_default(),
                            "title": final_title,
                            "targetFolder": folder_save,
                            "content": content_val,
                            "enabled": enabled
                        });
                        let st_cb = st_save.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:save-instance-instruction",
                            vec![json!({ "id": inst_id, "item": item_payload })],
                            cx,
                            move |outcome, cx| {
                                st_cb.update(cx, |s, cx| {
                                    if outcome.response.ok {
                                        s.close_modal(cx);
                                        s.push_toast(
                                            "Instruction saved",
                                            ToastKind::Success,
                                            cx,
                                        );
                                    } else {
                                        let err = outcome
                                            .response
                                            .error
                                            .unwrap_or_else(|| "Save failed".to_string());
                                        s.push_toast(err, ToastKind::Error, cx);
                                    }
                                });
                            },
                        );
                    },
                )),
        )
}
