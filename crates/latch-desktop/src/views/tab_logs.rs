use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, rgb, rgba, App, ClipboardItem, Entity, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled,
};

use crate::bridge::CoreBridge;
use crate::state::models::{format_time_short, InstanceView, LogEntry};
use crate::state::{AppStore, LogFilter, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, icon_size_for_font, BtnVariant};

pub fn render_logs_tab(
    inst: &InstanceView,
    store: &Entity<AppStore>,
    scroll_handle: &ScrollHandle,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let active_filter = snap.log_filter;
    let auto_scroll = snap.logs_auto_scroll;

    let filtered: Vec<&LogEntry> = inst
        .logs
        .iter()
        .filter(|e| active_filter.matches(e))
        .collect();
    let total_shown = filtered.len();
    let start_idx = total_shown.saturating_sub(500);
    let visible = &filtered[start_idx..];

    let filters = [
        ("log-filter-all", LogFilter::All, "All"),
        ("log-filter-server", LogFilter::Server, "Server"),
        ("log-filter-tunnel", LogFilter::Tunnel, "Tunnel"),
        ("log-filter-errors", LogFilter::Errors, "Errors"),
    ];

    let store_auto = store.clone();
    let store_copy = store.clone();
    let copy_text = visible
        .iter()
        .map(|e| {
            format!(
                "{} [{}] {}",
                format_time_short(e.ts),
                e.source.to_ascii_uppercase(),
                e.display_text()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let iid_clear = inst.id.clone();

    let toolbar = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(10.0))
        .flex_shrink_0()
        .child(
            div()
                .p(px(2.0))
                .rounded(px(999.0))
                .bg(p.surface_2)
                .border_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .gap(px(2.0))
                .children(filters.into_iter().map(|(id, f, label)| {
                    let is_active = active_filter == f;
                    let st = store.clone();
                    div()
                        .id(id)
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(999.0))
                        .bg(if is_active {
                            p.bg
                        } else {
                            rgba(0x00000000).into()
                        })
                        .border_1()
                        .border_color(if is_active {
                            p.border
                        } else {
                            rgba(0x00000000).into()
                        })
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_active { p.text } else { p.text_2 })
                        .cursor_pointer()
                        .hover(move |s| s.text_color(p.text))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            st.update(cx, |s, cx| {
                                s.log_filter = f;
                                s.logs_version = s.logs_version.wrapping_add(1);
                                cx.notify();
                            });
                        })
                        .child(label)
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("chk-logs-autoscroll")
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                        .text_color(p.text_2)
                        .hover(move |s| s.text_color(p.text))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            store_auto.update(cx, |s, cx| {
                                s.logs_auto_scroll = !s.logs_auto_scroll;
                                if s.logs_auto_scroll {
                                    s.logs_version = s.logs_version.wrapping_add(1);
                                }
                                cx.notify();
                            });
                        })
                        .child(
                            div()
                                .w(px(15.0))
                                .h(px(15.0))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(if auto_scroll {
                                    p.accent
                                } else {
                                    p.border_strong
                                })
                                .bg(if auto_scroll { p.accent } else { p.input_bg })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(p.accent_fg)
                                .when(auto_scroll, |this| {
                                    this.child(
                                        Icon::new(IconName::Check).size(icon_size_for_font(10.0)),
                                    )
                                }),
                        )
                        .child("Auto-scroll"),
                )
                .child(action_btn(
                    "btn-copy-all-logs",
                    "Copy Logs",
                    Some(IconName::Copy),
                    BtnVariant::Secondary,
                    visible.is_empty(),
                    true,
                    p,
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        store_copy.update(cx, |s, cx| {
                            s.push_toast("Copied visible logs", ToastKind::Success, cx);
                        });
                    },
                ))
                .child(action_btn(
                    "btn-clear-logs",
                    "Clear",
                    None,
                    BtnVariant::Ghost,
                    inst.logs.is_empty(),
                    true,
                    p,
                    move |_, _, cx| {
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:clear-logs",
                            vec![serde_json::Value::String(iid_clear.clone())],
                            Some("Cleared logs".to_string()),
                            cx,
                        );
                    },
                )),
        );

    let (col_ts, col_server, col_tunnel, col_system, col_err, col_warn, col_default, row_hover): (
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
    ) = if p.is_dark {
        (
            rgb(0x6e6e6e).into(),
            rgb(0x93c5fd).into(),
            rgb(0x4ade80).into(),
            rgb(0xfbbf24).into(),
            rgb(0xf87171).into(),
            rgb(0xfbbf24).into(),
            rgb(0xe2e8f0).into(),
            rgba(0xffffff0a).into(),
        )
    } else {
        (
            rgb(0x64748b).into(),
            rgb(0x1d4ed8).into(),
            rgb(0x15803d).into(),
            rgb(0xb45309).into(),
            rgb(0xdc2626).into(),
            rgb(0xb45309).into(),
            rgb(0x1e293b).into(),
            rgba(0x0000000a).into(),
        )
    };

    let console_rows: Vec<_> = visible
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let src_lower = entry.source.to_ascii_lowercase();
            let src_color = match src_lower.as_str() {
                "server" => col_server,
                "tunnel" => col_tunnel,
                "system" => col_system,
                _ => col_ts,
            };
            let msg_color = match entry.level.to_ascii_lowercase().as_str() {
                "error" => col_err,
                "warn" | "warning" => col_warn,
                _ => col_default,
            };
            let src_tag = format!("[{}]", entry.source.to_ascii_uppercase());
            let ts_str = format_time_short(entry.ts);
            let msg_str = entry.display_text().to_string();
            let copy_line = format!("{ts_str} {src_tag} {msg_str}");
            let st_line = store.clone();

            div()
                .id(SharedString::from(format!("log-row-{}-{}", entry.seq, idx)))
                .w_full()
                .py(px(1.5))
                .px(px(4.0))
                .rounded(px(4.0))
                .hover(move |s| s.bg(row_hover))
                .flex()
                .items_start()
                .gap(px(10.0))
                .text_size(gpui_kit::Rems(11.5 / 16.0))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_line.clone()));
                    st_line.update(cx, |s, cx| {
                        s.push_toast("Copied log line", ToastKind::Info, cx);
                    });
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(col_ts)
                        .child(ts_str),
                )
                .child(
                    div()
                        .w(px(64.0))
                        .flex_shrink_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(src_color)
                        .child(src_tag),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(msg_color)
                        .child(msg_str),
                )
        })
        .collect();

    let console_box = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .rounded(px(10.0))
        .bg(p.console_bg)
        .border_1()
        .border_color(p.border)
        .overflow_hidden()
        .child(
            div()
                .id("logs-console-scroll")
                .track_scroll(scroll_handle)
                .size_full()
                .px(px(14.0))
                .py(px(12.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .when(console_rows.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(gpui_kit::Rems(12.0 / 16.0))
                            .text_color(p.muted)
                            .child("No logs matching filter."),
                    )
                })
                .children(console_rows),
        )
        .vertical_scrollbar(scroll_handle);

    div()
        .w_full()
        .h_full()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(toolbar)
        .child(console_box)
}
