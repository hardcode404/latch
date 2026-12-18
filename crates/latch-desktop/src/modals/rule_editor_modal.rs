use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::{div, px, App, Entity, IntoElement, ParentElement, Styled};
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

const RULE_FILES: [(&str, &str); 4] = [
    ("AGENTS.md", "AGENTS.md (Standard)"),
    (".latchrules", ".latchrules"),
    ("CLAUDE.md", "CLAUDE.md"),
    (".cursorrules", ".cursorrules"),
];

#[allow(clippy::too_many_arguments)]
pub fn render_rule_editor_modal(
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    content_input: &Entity<TextareaState>,
    selected_folder: &str,
    selected_file: &str,
    open_dropdown: Option<&str>,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let folders = store
        .read(cx)
        .selected_instance()
        .map(|i| i.sorted_folders().ordered)
        .unwrap_or_default();

    let folder_options: Vec<(String, String)> = folders
        .iter()
        .map(|f| (f.clone(), format!("{} — {f}", folder_label(f))))
        .collect();
    let folder_label_cur = if selected_folder.is_empty() {
        "Select folder".to_string()
    } else {
        format!("{} — {selected_folder}", folder_label(selected_folder))
    };

    let file_options: Vec<(String, String)> = RULE_FILES
        .iter()
        .map(|(v, l)| ((*v).to_string(), (*l).to_string()))
        .collect();
    let file_label_cur = RULE_FILES
        .iter()
        .find(|(v, _)| v.eq_ignore_ascii_case(selected_file))
        .map(|(_, l)| (*l).to_string())
        .unwrap_or_else(|| selected_file.to_string());

    let st_x = store.clone();
    let st_cancel = store.clone();
    let st_save = store.clone();
    let host_f_tog = host.clone();
    let host_f_pick = host.clone();
    let host_r_tog = host.clone();
    let host_r_pick = host.clone();
    let st_lookup1 = store.clone();
    let st_lookup2 = store.clone();
    let content_save = content_input.clone();
    let folder_save = selected_folder.to_string();
    let file_save = selected_file.to_string();

    modal_card_frame(660.0, p)
        .child(modal_header_bar(
            format!("Project Rules ({selected_file})"),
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
                .gap(px(12.0))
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
                                .child(form_label("Workspace Folder", p))
                                .child(modal_select_dropdown(
                                    "btn-rule-modal-folder",
                                    "pop-rule-modal-folder",
                                    folder_label_cur,
                                    folder_options,
                                    open_dropdown == Some("rule-folder"),
                                    false,
                                    p,
                                    move |_, _, cx| {
                                        host_f_tog.update(cx, |h, cx| {
                                            h.open_dropdown = if h.open_dropdown.as_deref()
                                                == Some("rule-folder")
                                            {
                                                None
                                            } else {
                                                Some("rule-folder".to_string())
                                            };
                                            cx.notify();
                                        });
                                    },
                                    move |val, win, cx| {
                                        let existing = find_cached_rule_content(
                                            &st_lookup1,
                                            &val,
                                            &host_f_pick.read(cx).rule_file,
                                            cx,
                                        );
                                        host_f_pick.update(cx, |h, cx| {
                                            h.rule_folder = val;
                                            h.open_dropdown = None;
                                            if let Some(txt) = existing {
                                                h.rule_content_input.update(cx, |ed, cx| {
                                                    ed.set_value(txt, win, cx);
                                                });
                                            }
                                            cx.notify();
                                        });
                                    },
                                )),
                        )
                        .child(
                            div()
                                .w(px(220.0))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(form_label("Rule File", p))
                                .child(modal_select_dropdown(
                                    "btn-rule-modal-file",
                                    "pop-rule-modal-file",
                                    file_label_cur,
                                    file_options,
                                    open_dropdown == Some("rule-file"),
                                    false,
                                    p,
                                    move |_, _, cx| {
                                        host_r_tog.update(cx, |h, cx| {
                                            h.open_dropdown = if h.open_dropdown.as_deref()
                                                == Some("rule-file")
                                            {
                                                None
                                            } else {
                                                Some("rule-file".to_string())
                                            };
                                            cx.notify();
                                        });
                                    },
                                    move |val, win, cx| {
                                        let folder_now = host_r_pick.read(cx).rule_folder.clone();
                                        let existing = find_cached_rule_content(
                                            &st_lookup2,
                                            &folder_now,
                                            &val,
                                            cx,
                                        );
                                        host_r_pick.update(cx, |h, cx| {
                                            h.rule_file = val;
                                            h.open_dropdown = None;
                                            if let Some(txt) = existing {
                                                h.rule_content_input.update(cx, |ed, cx| {
                                                    ed.set_value(txt, win, cx);
                                                });
                                            }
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
                        .child(form_label(
                            "Markdown Instructions (Auto-injected into MCP server instructions)",
                            p,
                        ))
                        .child(
                            div()
                                .w_full()
                                .h(px(260.0))
                                .rounded(px(8.0))
                                .bg(p.console_bg)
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
                ),
        )
        .child(
            modal_footer_bar(p)
                .child(action_btn(
                    "btn-cancel-rule-modal",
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
                    "btn-save-rule-modal",
                    "Save Rule File",
                    None,
                    BtnVariant::Primary,
                    folder_save.is_empty(),
                    false,
                    p,
                    move |_, _, cx| {
                        let content = content_save.read(cx).value().to_string();
                        let st_cb = st_save.clone();
                        let fname_cb = file_save.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:save-rule-file",
                            vec![json!({
                                "folderPath": folder_save,
                                "fileName": file_save,
                                "content": content
                            })],
                            cx,
                            move |outcome, cx| {
                                st_cb.update(cx, |s, cx| {
                                    if outcome.response.ok {
                                        s.close_modal(cx);
                                        s.push_toast(
                                            format!("Saved {fname_cb}"),
                                            ToastKind::Success,
                                            cx,
                                        );
                                    } else {
                                        let err = outcome
                                            .response
                                            .error
                                            .unwrap_or_else(|| "Save rule failed".to_string());
                                        s.push_toast(err, ToastKind::Error, cx);
                                    }
                                });
                                if outcome.response.ok {
                                    CoreBridge::global(cx).clone().refresh_intel_for_current(cx);
                                }
                            },
                        );
                    },
                )),
        )
}

pub fn find_cached_rule_content(
    store: &Entity<AppStore>,
    folder: &str,
    file_name: &str,
    cx: &App,
) -> Option<String> {
    let snap = store.read(cx);
    if let Some(found) = snap.intel_cache.rules.iter().find(|r| {
        r.file_name.eq_ignore_ascii_case(file_name)
            && (folder.is_empty() || r.folder.eq_ignore_ascii_case(folder))
    }) {
        return Some(found.content.clone());
    }
    if !folder.is_empty() && !file_name.is_empty() {
        let norm_name = file_name.trim().replace('\\', "/");
        let allowed = matches!(
            norm_name.as_str(),
            ".latchrules"
                | "AGENTS.md"
                | "CLAUDE.md"
                | "GEMINI.md"
                | ".cursorrules"
                | ".windsurfrules"
                | ".clinerules"
                | ".github/copilot-instructions.md"
        );
        if !allowed {
            return None;
        }
        let dir = std::path::Path::new(folder);
        let canon_dir = std::fs::canonicalize(dir).ok()?;
        let candidate = dir.join(norm_name);
        let sym_meta = std::fs::symlink_metadata(&candidate).ok()?;
        if sym_meta.file_type().is_symlink() || !sym_meta.is_file() || sym_meta.len() > 1024 * 1024 {
            return None;
        }
        let canon_file = std::fs::canonicalize(&candidate).ok()?;
        if !canon_file.starts_with(&canon_dir) {
            return None;
        }
        if let Ok(text) = std::fs::read_to_string(&canon_file) {
            return Some(text);
        }
    }
    None
}
