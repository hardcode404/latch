use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, App, ClipboardItem, Entity, InteractiveElement,
    IntoElement, ParentElement, SharedString, Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::modals::ui::{modal_card_frame, modal_header_bar};
use crate::state::models::format_time_short;
use crate::state::{AppStore, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, BtnVariant};

pub fn render_command_log_modal(
    store: &Entity<AppStore>,
    inst_id: &str,
    cmd_id: &str,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let snap = store.read(cx);
    let cmd = snap
        .instance_by_id(inst_id)
        .and_then(|i| i.commands.iter().find(|c| c.id == cmd_id))
        .cloned();
    let cache_key = format!("{inst_id}::{cmd_id}");
    let cached_out = snap.cmd_full_output_cache.get(&cache_key).cloned();

    let (title, meta, output, is_running, full_copy) = if let Some(c) = cmd {
        let exit_str = match c.exit_code {
            Some(code) => format!(" (exit {code})"),
            None => String::new(),
        };
        let body = cached_out
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(c.output.as_str());
        let display = if body.is_empty() {
            "(No output captured yet)".to_string()
        } else {
            body.to_string()
        };
        let copy_txt = c.format_log_text(cached_out.as_deref().filter(|s| !s.is_empty()));
        (
            format!("Command: {}", c.command),
            format!(
                "Status: {}{exit_str} · Started: {}",
                c.status,
                format_time_short(c.started_at)
            ),
            display,
            c.is_running(),
            copy_txt,
        )
    } else {
        (
            "Command Log".to_string(),
            "Command no longer exists".to_string(),
            String::new(),
            false,
            String::new(),
        )
    };

    let iid_stop = inst_id.to_string();
    let cid_stop = cmd_id.to_string();
    let st_x = store.clone();
    let store_copy = store.clone();
    let store_close = store.clone();

    modal_card_frame(700.0, p)
        .child(modal_header_bar(
            title,
            Some(SharedString::from(meta)),
            p,
            move |_, _, cx| {
                st_x.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        ))
        .child(
            div()
                .p(px(16.0))
                .child(
                    div()
                        .id("cmd-log-modal-scroll")
                        .w_full()
                        .min_h(px(260.0))
                        .max_h(px(400.0))
                        .overflow_y_scrollbar()
                        .p(px(12.0))
                        .rounded(px(8.0))
                        .bg(p.console_bg)
                        .border_1()
                        .border_color(p.border)
                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                        .text_color(if p.is_dark {
                            gpui_kit::rgb(0xe2e8f0).into()
                        } else {
                            p.text
                        })
                        .child(output),
                ),
        )
        .child(
            div()
                .w_full()
                .px(px(20.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(p.border)
                .bg(p.sidebar_bg)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(div().when(is_running, |this| {
                    this.child(action_btn(
                        "btn-cmd-modal-stop",
                        "Stop Command",
                        Some(IconName::Square),
                        BtnVariant::Danger,
                        false,
                        false,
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
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_btn(
                            "btn-cmd-modal-copy",
                            "Copy Output",
                            Some(IconName::Copy),
                            BtnVariant::Secondary,
                            full_copy.is_empty(),
                            false,
                            p,
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(full_copy.clone()));
                                store_copy.update(cx, |s, cx| {
                                    s.push_toast("Copied command log", ToastKind::Success, cx);
                                });
                            },
                        ))
                        .child(action_btn(
                            "btn-cmd-modal-close",
                            "Close",
                            None,
                            BtnVariant::Primary,
                            false,
                            false,
                            p,
                            move |_, _, cx| {
                                store_close.update(cx, |s, cx| {
                                    s.close_modal(cx);
                                });
                            },
                        )),
                ),
        )
}
