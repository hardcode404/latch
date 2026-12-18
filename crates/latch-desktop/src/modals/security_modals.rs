use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, App, ClipboardItem, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Size, Styled,
};
use serde_json::{json, Value};

use crate::bridge::CoreBridge;
use crate::modals::ui::{
    ag_group, form_checkbox_row, form_hint, modal_card_frame_viewport, modal_footer_bar,
    modal_header_bar,
};
use crate::modals::ModalHost;
use crate::state::{AppStore, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, BtnVariant};

#[derive(Debug, Clone, Default)]
pub struct RotationDueItem {
    pub id: String,
    pub name: String,
    pub days_since: u64,
}

#[derive(Debug, Clone)]
pub struct RotationReminderState {
    pub loading: bool,
    pub due_instances: Vec<RotationDueItem>,
    pub has_tailscale: bool,
    pub rotate_tokens: bool,
    pub rotate_tailscale: bool,
    pub busy: bool,
}

impl Default for RotationReminderState {
    fn default() -> Self {
        Self {
            loading: false,
            due_instances: Vec::new(),
            has_tailscale: false,
            rotate_tokens: true,
            rotate_tailscale: false,
            busy: false,
        }
    }
}

/// Async-only rotation reminder fetch safe to invoke from `ModalHost::hydrate_for_modal`.
pub fn fetch_rotation_reminder(host: Entity<ModalHost>, cx: &mut App) {
    CoreBridge::global(cx).clone().invoke(
        "latch:get-rotation-reminder",
        vec![],
        cx,
        move |outcome, cx| {
            let mut due = Vec::new();
            let mut has_ts = false;
            if let Some(res) = outcome.response.result {
                has_ts = res
                    .get("hasTailscale")
                    .or_else(|| res.get("tailscaleDue"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if let Some(arr) = res
                    .get("dueInstances")
                    .or_else(|| res.get("instances"))
                    .and_then(Value::as_array)
                {
                    for item in arr {
                        let id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("Instance")
                            .to_string();
                        let days_since = item
                            .get("daysSince")
                            .or_else(|| item.get("ageDays"))
                            .and_then(Value::as_u64)
                            .unwrap_or(7);
                        due.push(RotationDueItem {
                            id,
                            name,
                            days_since,
                        });
                    }
                }
            }
            host.update(cx, |m, cx| {
                m.rotation_state.loading = false;
                m.rotation_state.due_instances = due;
                m.rotation_state.has_tailscale = has_ts;
                cx.notify();
            });
        },
    );
}

pub fn render_rotation_reminder_modal(
    rs: &RotationReminderState,
    host: &Entity<ModalHost>,
    store: &Entity<AppStore>,
    viewport: Size<Pixels>,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let vh: f32 = viewport.height.into();
    let body_max_h = (vh - 175.0).max(240.0);
    let loading = rs.loading;
    let busy = rs.busy;
    let due_items = rs.due_instances.clone();
    let has_ts = rs.has_tailscale
        || store
            .read(cx)
            .instances
            .iter()
            .any(|i| i.tunnel_provider.eq_ignore_ascii_case("tailscale"));
    let rotate_tokens = rs.rotate_tokens;
    let rotate_tailscale = rs.rotate_tailscale;

    let st_x = store.clone();
    let h_tok = host.clone();
    let h_ts = host.clone();
    let st_disable = store.clone();
    let st_snooze = store.clone();
    let h_do = host.clone();
    let st_do = store.clone();

    modal_card_frame_viewport(560.0, viewport, p)
        .child(modal_header_bar(
            "Weekly Security Check-In",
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
                .id("rot-rem-scroll")
                .max_h(px(body_max_h))
                .px(px(20.0))
                .py(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .overflow_y_scrollbar()
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                        .text_color(p.text_2)
                        .child("It has been over a week since your last credential rotation. Rotating your MCP auth token (and optionally your Tailscale hostname) helps keep public tunnel endpoints secure."),
                )
                .when(loading, |this| {
                    this.child(form_hint("Checking instance token ages…", p))
                })
                .when(!due_items.is_empty(), |this| {
                    this.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .children(due_items.iter().enumerate().map(|(idx, item)| {
                                div()
                                    .id(SharedString::from(format!("rot-due-{idx}")))
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .rounded(px(8.0))
                                    .bg(p.bg)
                                    .border_1()
                                    .border_color(p.border)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(gpui_kit::Rems(12.5 / 16.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text)
                                            .child(item.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(gpui_kit::Rems(11.5 / 16.0))
                                            .text_color(p.amber)
                                            .child(format!("{}d since rotation", item.days_since)),
                                    )
                            })),
                    )
                })
                .child(
                    ag_group(p)
                        .child(div().px(px(12.0)).py(px(10.0)).child(form_checkbox_row(
                            "chk-rotate-tokens-now",
                            "Regenerate Auth Token(s) — invalidates previous tokens immediately",
                            rotate_tokens,
                            p,
                            move |_, _, cx| {
                                h_tok.update(cx, |m, cx| {
                                    m.rotation_state.rotate_tokens =
                                        !m.rotation_state.rotate_tokens;
                                    cx.notify();
                                });
                            },
                        )))
                        .when(has_ts, |this| {
                            this.child(
                                div()
                                    .px(px(12.0))
                                    .py(px(10.0))
                                    .border_t_1()
                                    .border_color(p.border)
                                    .child(form_checkbox_row(
                                        "chk-rotate-ts-now",
                                        "Rotate Tailscale Hostname — changes this PC's MagicDNS prefix to a fresh random latch-xxxxxx name",
                                        rotate_tailscale,
                                        p,
                                        move |_, _, cx| {
                                            h_ts.update(cx, |m, cx| {
                                                m.rotation_state.rotate_tailscale =
                                                    !m.rotation_state.rotate_tailscale;
                                                cx.notify();
                                            });
                                        },
                                    )),
                            )
                        }),
                )
                .child(form_hint(
                    "After rotating, paste the newly copied MCP Endpoint URL into Gemini / Claude / ChatGPT.",
                    p,
                )),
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
                .child(action_btn(
                    "btn-disable-rot-rem",
                    "Don't Ask Again",
                    None,
                    BtnVariant::Ghost,
                    busy,
                    true,
                    p,
                    move |_, _, cx| {
                        let st_cb = st_disable.clone();
                        CoreBridge::global(cx).clone().invoke(
                            "latch:update-settings",
                            vec![json!({ "patch": { "weeklyRotationReminder": false } })],
                            cx,
                            move |outcome, cx| {
                                st_cb.update(cx, |s, cx| {
                                    if let Some(res) = outcome.response.result {
                                        s.apply_settings_patch(&res, cx);
                                    }
                                    s.close_modal(cx);
                                    s.push_toast("Weekly rotation reminder disabled", ToastKind::Info, cx);
                                });
                            },
                        );
                    },
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_btn(
                            "btn-snooze-rot-rem",
                            "Remind in 7 Days",
                            None,
                            BtnVariant::Secondary,
                            busy,
                            false,
                            p,
                            move |_, _, cx| {
                                let st_cb = st_snooze.clone();
                                CoreBridge::global(cx).clone().invoke(
                                    "latch:snooze-rotation-reminder",
                                    vec![json!({ "days": 7 })],
                                    cx,
                                    move |_, cx| {
                                        st_cb.update(cx, |s, cx| {
                                            s.close_modal(cx);
                                            s.push_toast("Reminder snoozed for 7 days", ToastKind::Info, cx);
                                        });
                                    },
                                );
                            },
                        ))
                        .child(action_btn(
                            "btn-do-rot-now",
                            if busy { "Rotating…" } else { "Rotate Selected Now" },
                            None,
                            BtnVariant::Primary,
                            busy || (!rotate_tokens && !rotate_tailscale),
                            false,
                            p,
                            move |_, _, cx| {
                                let ids: Vec<String> = due_items.iter().map(|d| d.id.clone()).collect();
                                h_do.update(cx, |m, cx| {
                                    m.rotation_state.busy = true;
                                    cx.notify();
                                });
                                let h_cb = h_do.clone();
                                let st_cb = st_do.clone();
                                CoreBridge::global(cx).clone().invoke(
                                    "latch:perform-rotation",
                                    vec![json!({
                                        "rotateTokens": rotate_tokens,
                                        "rotateTailscale": rotate_tailscale,
                                        "instanceIds": ids
                                    })],
                                    cx,
                                    move |outcome, cx| {
                                        h_cb.update(cx, |m, cx| {
                                            m.rotation_state.busy = false;
                                            cx.notify();
                                        });
                                        st_cb.update(cx, |s, cx| {
                                            if outcome.response.ok {
                                                s.close_modal(cx);
                                                s.push_toast(
                                                    "Security credentials rotated. Copy the new MCP URL.",
                                                    ToastKind::Success,
                                                    cx,
                                                );
                                            } else {
                                                let err = outcome
                                                    .response
                                                    .error
                                                    .unwrap_or_else(|| "Rotation failed".into());
                                                s.push_toast(err, ToastKind::Error, cx);
                                            }
                                        });
                                    },
                                );
                            },
                        )),
                ),
        )
}

pub fn render_link_regenerated_modal(
    store: &Entity<AppStore>,
    viewport: Size<Pixels>,
    p: LatchPalette,
    cx: &App,
) -> impl IntoElement {
    let vh: f32 = viewport.height.into();
    let body_max_h = (vh - 175.0).max(240.0);
    let snap = store.read(cx);
    let mut entries: Vec<(String, String)> = Vec::new();
    if let Some(val) = &snap.last_link_regen {
        let items: Vec<&Value> = if let Some(arr) = val.as_array() {
            arr.iter().collect()
        } else if let Some(arr) = val.get("items").and_then(Value::as_array) {
            arr.iter().collect()
        } else {
            vec![val]
        };
        for item in items {
            let name = item
                .get("name")
                .or_else(|| item.get("instanceName"))
                .and_then(Value::as_str)
                .unwrap_or("Instance")
                .to_string();
            let url = item
                .get("endpointUrl")
                .or_else(|| item.get("mcpUrl"))
                .or_else(|| item.get("tunnelUrl"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !url.is_empty() {
                entries.push((name, url));
            }
        }
    }
    if entries.is_empty() {
        for inst in &snap.instances {
            let ep = if !inst.mcp_url.is_empty() {
                inst.mcp_url.clone()
            } else {
                inst.local_mcp_url.clone()
            };
            if !ep.is_empty() {
                entries.push((inst.name.clone(), ep));
            }
        }
    }

    let st_x = store.clone();
    let st_done = store.clone();

    modal_card_frame_viewport(660.0, viewport, p)
        .child(modal_header_bar(
            "New Cloudflare Link Generated",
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
                .id("link-regen-scroll")
                .max_h(px(body_max_h))
                .px(px(20.0))
                .py(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .overflow_y_scrollbar()
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                        .text_color(p.text_2)
                        .child("Cloudflare Quick Tunnel assigned a new temporary URL after restart. Copy the updated URL into your AI client, or switch to Tailscale Funnel for a permanent URL."),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .children(entries.into_iter().enumerate().map(|(idx, (name, url))| {
                            let url_copy = url.clone();
                            let st_c = store.clone();
                            div()
                                .id(SharedString::from(format!("regen-row-{idx}")))
                                .w_full()
                                .px(px(12.0))
                                .py(px(10.0))
                                .rounded(px(9.0))
                                .bg(p.bg)
                                .border_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            div()
                                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text)
                                                .child(name),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                                .text_color(p.muted)
                                                .child(url),
                                        ),
                                )
                                .child(action_btn(
                                    SharedString::from(format!("btn-copy-regen-{idx}")),
                                    "Copy URL",
                                    Some(IconName::Copy),
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            url_copy.clone(),
                                        ));
                                        st_c.update(cx, |s, cx| {
                                            s.push_toast(
                                                "Copied updated MCP URL",
                                                ToastKind::Success,
                                                cx,
                                            );
                                        });
                                    },
                                ))
                        })),
                ),
        )
        .child(modal_footer_bar(p).child(action_btn(
            "btn-close-regen",
            "Done",
            None,
            BtnVariant::Primary,
            false,
            false,
            p,
            move |_, _, cx| {
                st_done.update(cx, |s, cx| {
                    s.close_modal(cx);
                });
            },
        )))
}
