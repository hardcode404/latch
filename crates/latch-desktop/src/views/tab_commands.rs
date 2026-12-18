use gpui_kit::assets::IconName;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, App, ClipboardItem, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::models::{
    approval_label, folder_label, format_time_short, CommandItem, InstanceView,
};
use crate::state::{ActiveModal, AppStore, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, calm_btn, folder_tag, BtnVariant, CalmTone};

pub fn render_commands_tab(
    inst: &InstanceView,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let folder_filter = snap.folder_filter.clone();
    let is_folder_filtered = !folder_filter.is_empty() && !folder_filter.eq_ignore_ascii_case("all");

    let all_count = inst.commands.len();
    let cmds = inst.filtered_commands(&folder_filter);
    let running_count = cmds.iter().filter(|c| c.is_running()).count();
    let exited_count = cmds.len().saturating_sub(running_count);
    let total_exited_count = inst.commands.iter().filter(|c| !c.is_running()).count();

    let folders = inst.sorted_folders().ordered;
    let show_folder_tag = !is_folder_filtered && folders.len() > 1;

    let summary_meta = if !cmds.is_empty() {
        let suffix = if is_folder_filtered {
            format!(" · {}", folder_label(&folder_filter))
        } else {
            String::new()
        };
        format!("{running_count} running · {exited_count} exited{suffix}")
    } else if is_folder_filtered && all_count > 0 {
        format!("0 in {}", folder_label(&folder_filter))
    } else {
        String::new()
    };

    let clear_label = if is_folder_filtered {
        if exited_count > 0 {
            format!("Clear Folder Exited ({exited_count})")
        } else {
            "Clear Folder Exited".to_string()
        }
    } else if exited_count > 0 {
        format!("Clear Exited ({exited_count})")
    } else {
        "Clear Exited".to_string()
    };
    let clear_all_label = if total_exited_count > 0 {
        format!("Clear All Exited ({total_exited_count})")
    } else {
        "Clear All Exited".to_string()
    };

    let iid_clear = inst.id.clone();
    let folder_clear = if is_folder_filtered {
        folder_filter.clone()
    } else {
        String::new()
    };
    let iid_clear_all = inst.id.clone();
    let store_clear = store.clone();
    let store_clear_all = store.clone();

    let header = div()
        .w_full()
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
                        .text_size(gpui_kit::Rems(13.0 / 16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Shell Commands"),
                )
                .when(!summary_meta.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(gpui_kit::Rems(11.5 / 16.0))
                            .text_color(p.muted)
                            .child(summary_meta),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(action_btn(
                    "btn-clear-exited-cmds",
                    clear_label,
                    None,
                    BtnVariant::Secondary,
                    exited_count == 0,
                    true,
                    p,
                    move |_, _, cx| {
                        let st = store_clear.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:clear-exited-commands",
                            vec![json!({ "id": iid_clear, "folder": folder_clear })],
                            cx,
                            move |outcome, cx| {
                                st.update(cx, |s, cx| {
                                    if outcome.response.ok {
                                        let removed = outcome
                                            .response
                                            .result
                                            .as_ref()
                                            .and_then(|v| v.as_u64())
                                            .unwrap_or(0);
                                        if removed > 0 {
                                            let suffix = if removed == 1 { "" } else { "s" };
                                            s.push_toast(
                                                format!("Cleared {removed} exited command{suffix}"),
                                                ToastKind::Success,
                                                cx,
                                            );
                                        } else {
                                            s.push_toast(
                                                "No exited commands to clear",
                                                ToastKind::Info,
                                                cx,
                                            );
                                        }
                                    } else {
                                        let err = outcome
                                            .response
                                            .error
                                            .unwrap_or_else(|| "Clear commands failed".to_string());
                                        s.push_toast(err, ToastKind::Error, cx);
                                    }
                                });
                            },
                        );
                    },
                ))
                .when(is_folder_filtered, |this| {
                    this.child(action_btn(
                        "btn-clear-all-exited-cmds",
                        clear_all_label,
                        None,
                        BtnVariant::Secondary,
                        total_exited_count == 0,
                        true,
                        p,
                        move |_, _, cx| {
                            let st = store_clear_all.clone();
                            CoreBridge::global(cx).clone().invoke(
                                "latch:clear-exited-commands",
                                vec![json!({ "id": iid_clear_all, "folder": "" })],
                                cx,
                                move |outcome, cx| {
                                    st.update(cx, |s, cx| {
                                        if outcome.response.ok {
                                            let removed = outcome
                                                .response
                                                .result
                                                .as_ref()
                                                .and_then(|v| v.as_u64())
                                                .unwrap_or(0);
                                            if removed > 0 {
                                                let suffix = if removed == 1 { "" } else { "s" };
                                                s.push_toast(
                                                    format!("Cleared {removed} exited command{suffix} across instance"),
                                                    ToastKind::Success,
                                                    cx,
                                                );
                                            } else {
                                                s.push_toast(
                                                    "No exited commands to clear",
                                                    ToastKind::Info,
                                                    cx,
                                                );
                                            }
                                        } else {
                                            let err = outcome
                                                .response
                                                .error
                                                .unwrap_or_else(|| "Clear commands failed".to_string());
                                            s.push_toast(err, ToastKind::Error, cx);
                                        }
                                    });
                                },
                            );
                        },
                    ))
                }),
        );

    let body: gpui_kit::AnyElement = if cmds.is_empty() {
        if all_count > 0 && is_folder_filtered {
            div()
                .w_full()
                .px(px(18.0))
                .py(px(26.0))
                .rounded(px(10.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(5.0))
                .text_center()
                .child(
                    div()
                        .text_size(gpui_kit::Rems(13.5 / 16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(format!(
                            "No shell commands in {}",
                            folder_label(&folder_filter)
                        )),
                )
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.muted)
                        .child(format!(
                            "{all_count} command{} recorded in other folders. Select All Folders in the sidebar to view all.",
                            if all_count == 1 { "" } else { "s" }
                        )),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .px(px(18.0))
                .py(px(28.0))
                .rounded(px(10.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .text_center()
                .child(
                    div()
                        .text_size(gpui_kit::Rems(13.5 / 16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("No shell commands executed yet"),
                )
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.muted)
                        .child("Live shell output, exit codes, and stop controls appear here when your AI client runs commands."),
                )
                .child({
                    let is_turbo = inst.approval_mode.eq_ignore_ascii_case("turbo");
                    div()
                        .mt(px(4.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(999.0))
                        .bg(if is_turbo { p.amber_soft } else { p.surface_2 })
                        .border_1()
                        .border_color(if is_turbo { p.amber_border } else { p.border })
                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                        .font_weight(if is_turbo {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_turbo { p.amber } else { p.text_2 })
                        .child(format!("Approval Mode: {}", approval_label(&inst.approval_mode)))
                })
                .into_any_element()
        }
    } else {
        let rows: Vec<_> = cmds
            .iter()
            .map(|cmd| render_command_card(inst, cmd, show_folder_tag, store, p))
            .collect();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(rows)
            .into_any_element()
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header)
        .child(body)
}

fn render_command_card(
    inst: &InstanceView,
    cmd: &CommandItem,
    show_folder_tag: bool,
    store: &Entity<AppStore>,
    p: LatchPalette,
) -> impl IntoElement {
    let is_running = cmd.is_running();
    let owner_folder = cmd.resolve_owner_folder(inst);
    let exit_part = match cmd.exit_code {
        Some(c) => format!(" (exit {c})"),
        None => String::new(),
    };
    let time_part = format_time_short(cmd.started_at);
    let sub_line = if time_part.is_empty() {
        format!("Status: {}{exit_part}", cmd.status)
    } else {
        format!("Status: {}{exit_part} · {time_part}", cmd.status)
    };

    let last_output_line = cmd
        .output
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().chars().take(140).collect::<String>());

    let iid_open = inst.id.clone();
    let cid_open = cmd.id.clone();
    let store_open = store.clone();

    let iid_view = inst.id.clone();
    let cid_view = cmd.id.clone();
    let store_view = store.clone();

    let iid_copy = inst.id.clone();
    let cmd_copy = cmd.clone();
    let store_copy = store.clone();

    let iid_stop = inst.id.clone();
    let cid_stop = cmd.id.clone();

    let command_text = cmd
        .command
        .replace(['\r', '\n', '\t'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    div()
        .id(SharedString::from(format!("cmd-card-{}", cmd.id)))
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .rounded(px(10.0))
        .bg(if is_running { p.accent_soft } else { p.surface })
        .border_1()
        .border_color(if is_running {
            p.accent_border
        } else {
            p.border
        })
        .cursor_pointer()
        .hover(move |s| {
            if is_running {
                s.border_color(p.accent)
            } else {
                s.bg(p.surface_hover).border_color(p.border_strong)
            }
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            store_open.update(cx, |s, cx| {
                s.open_modal(
                    ActiveModal::CommandLog {
                        inst_id: iid_open.clone(),
                        cmd_id: cid_open.clone(),
                    },
                    cx,
                );
            });
            CoreBridge::global(cx).clone().fetch_full_command_output(
                iid_open.clone(),
                cid_open.clone(),
                cx,
                |_, _| {},
            );
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(is_running, |this| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .bg(p.green_soft)
                                    .border_1()
                                    .border_color(p.green_border)
                                    .text_size(gpui_kit::Rems(10.0 / 16.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.green)
                                    .child("RUNNING"),
                            )
                        })
                        .when(show_folder_tag && !owner_folder.is_empty(), |this| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .child(folder_tag(folder_label(&owner_folder), p)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .w_full()
                            .min_w_0()
                            .truncate()
                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child(command_text),
                        ),
                )
                .child(
                    div()
                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                        .text_color(p.muted)
                        .child(sub_line),
                )
                .when_some(last_output_line, |this, line| {
                    this.child(
                        div()
                            .mt(px(2.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(p.console_bg)
                            .border_1()
                            .border_color(p.border)
                            .truncate()
                            .text_size(gpui_kit::Rems(11.0 / 16.0))
                            .text_color(p.text_2)
                            .child(line),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(calm_btn(
                    SharedString::from(format!("btn-cmd-view-{}", cmd.id)),
                    "View Log",
                    None,
                    CalmTone::Default,
                    p,
                    move |_, _, cx| {
                        store_view.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::CommandLog {
                                    inst_id: iid_view.clone(),
                                    cmd_id: cid_view.clone(),
                                },
                                cx,
                            );
                        });
                        CoreBridge::global(cx).clone().fetch_full_command_output(
                            iid_view.clone(),
                            cid_view.clone(),
                            cx,
                            |_, _| {},
                        );
                    },
                ))
                .child(calm_btn(
                    SharedString::from(format!("btn-cmd-copy-{}", cmd.id)),
                    "Copy",
                    Some(IconName::Copy),
                    CalmTone::Default,
                    p,
                    move |_, _, cx| {
                        let cmd_c = cmd_copy.clone();
                        let st_c = store_copy.clone();
                        CoreBridge::global(cx).clone().fetch_full_command_output(
                            iid_copy.clone(),
                            cmd_copy.id.clone(),
                            cx,
                            move |full_out, cx| {
                                let text = cmd_c.format_log_text(if full_out.is_empty() {
                                    None
                                } else {
                                    Some(full_out.as_str())
                                });
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                st_c.update(cx, |s, cx| {
                                    s.push_toast("Copied command log", ToastKind::Success, cx);
                                });
                            },
                        );
                    },
                ))
                .when(is_running, |this| {
                    this.child(action_btn(
                        SharedString::from(format!("btn-cmd-stop-{}", cmd.id)),
                        "Stop",
                        Some(IconName::Square),
                        BtnVariant::Danger,
                        false,
                        true,
                        p,
                        move |_, _, cx| {
                            CoreBridge::global(cx).clone().invoke_toast(
                                "latch:stop-command",
                                vec![json!({ "id": iid_stop, "cmdId": cid_stop })],
                                Some("Stop signal sent".to_string()),
                                cx,
                            );
                        },
                    ))
                }),
        )
}
