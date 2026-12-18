use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    deferred, div, prelude::FluentBuilder as _, px, Animation, AnimationExt as _, App, Entity,
    FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::models::{approval_label, folder_label, mask_mcp_url, InstanceView};
use crate::state::{ActiveModal, AppStore, OpenPopup, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{
    action_btn, dropdown_item, field_caption, icon_btn_xs, icon_size_for_font, BtnVariant,
};

pub fn render_approval_banner(inst: &InstanceView, cx: &App) -> Option<gpui_kit::AnyElement> {
    let req = inst.approvals.first()?;
    let p = *LatchPalette::global(cx);
    let count = inst.approvals.len();

    let id_approve = inst.id.clone();
    let ap_id_approve = req.id.clone();

    let id_always = inst.id.clone();
    let ap_id_always = req.id.clone();
    let prefix = req.command_prefix.clone();
    let prefix_btn = prefix.clone();

    let id_deny = inst.id.clone();
    let ap_id_deny = req.id.clone();

    let detail_trimmed = req.detail.trim();
    let is_long_detail = detail_trimmed.contains('\n') || detail_trimmed.chars().count() > 80;
    let detail_inline = (!detail_trimmed.is_empty() && !is_long_detail)
        .then(|| detail_trimmed.to_string());
    let detail_block = (!detail_trimmed.is_empty() && is_long_detail)
        .then(|| detail_trimmed.replace("\r\n", "\n"));
    let prefix_display = if prefix_btn.chars().count() > 28 {
        let short: String = prefix_btn.chars().take(27).collect();
        format!("{short}…")
    } else {
        prefix_btn
    };

    Some(
        div()
            .w_full()
            .min_w_0()
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(9.0))
            .bg(p.amber_soft)
            .border_1()
            .border_color(p.amber_border)
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                // Top row: title + optional short inline detail on left, action buttons pinned on right
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .text_size(gpui_kit::Rems(12.5 / 16.0))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.amber)
                                    .flex_shrink_0()
                                    .child(format!("Approval Required ({count}):")),
                            )
                            .child(
                                div()
                                    .text_color(p.text)
                                    .flex_shrink_0()
                                    .child(req.action.clone()),
                            )
                            .when_some(detail_inline, |this, detail| {
                                this.child(
                                    div()
                                        .max_w(px(480.0))
                                        .min_w_0()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .bg(p.surface)
                                        .border_1()
                                        .border_color(p.border)
                                        .truncate()
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.text)
                                        .child(detail),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(action_btn(
                                "btn-approve-req",
                                "Approve",
                                Some(IconName::Check),
                                BtnVariant::Primary,
                                false,
                                true,
                                p,
                                move |_, _, cx| {
                                    CoreBridge::global(cx).clone().invoke_toast(
                                        "latch:answer-approval",
                                        vec![json!({
                                            "id": id_approve,
                                            "approvalId": ap_id_approve,
                                            "approved": true,
                                            "alwaysAllowPrefix": ""
                                        })],
                                        None,
                                        cx,
                                    );
                                },
                            ))
                            .when(!prefix.is_empty(), |this| {
                                let pfx_label = format!("Always Allow {prefix_display}");
                                this.child(action_btn(
                                    "btn-always-allow-req",
                                    pfx_label,
                                    Some(IconName::ShieldCheck),
                                    BtnVariant::Secondary,
                                    false,
                                    true,
                                    p,
                                    move |_, _, cx| {
                                        CoreBridge::global(cx).clone().invoke_toast(
                                            "latch:answer-approval",
                                            vec![json!({
                                                "id": id_always,
                                                "approvalId": ap_id_always,
                                                "approved": true,
                                                "alwaysAllowPrefix": prefix
                                            })],
                                            Some(format!("Always allowing \"{prefix}\"")),
                                            cx,
                                        );
                                    },
                                ))
                            })
                            .child(action_btn(
                                "btn-deny-req",
                                "Deny",
                                Some(IconName::X),
                                BtnVariant::Danger,
                                false,
                                true,
                                p,
                                move |_, _, cx| {
                                    CoreBridge::global(cx).clone().invoke_toast(
                                        "latch:answer-approval",
                                        vec![json!({
                                            "id": id_deny,
                                            "approvalId": ap_id_deny,
                                            "approved": false,
                                            "alwaysAllowPrefix": ""
                                        })],
                                        None,
                                        cx,
                                    );
                                },
                            )),
                    ),
            )
            .when(!req.reason.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                        .text_color(p.muted)
                        .child(req.reason.clone()),
                )
            })
            .when_some(detail_block, |this, detail| {
                let block_id = SharedString::from(format!("approval-detail-scroll-{}", req.id));
                let lines: Vec<gpui_kit::AnyElement> = detail
                    .split('\n')
                    .map(|line| {
                        let txt = if line.is_empty() {
                            " ".to_string()
                        } else {
                            line.to_string()
                        };
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(gpui_kit::Rems(11.5 / 16.0))
                            .text_color(p.text)
                            .child(txt)
                            .into_any_element()
                    })
                    .collect();
                this.child(
                    div()
                        .id(block_id)
                        .w_full()
                        .min_w_0()
                        .max_h(px(160.0))
                        .rounded(px(7.0))
                        .bg(p.console_bg)
                        .border_1()
                        .border_color(p.border_strong)
                        .px(px(10.0))
                        .py(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .overflow_y_scrollbar()
                        .children(lines),
                )
            })
            .into_any_element(),
    )
}

pub fn render_tunnel_banner(inst: &InstanceView, cx: &App) -> Option<gpui_kit::AnyElement> {
    if inst.tunnel_status != "error" && inst.tunnel_action_url.is_empty() {
        return None;
    }
    let p = *LatchPalette::global(cx);
    let msg = if inst.error_message.is_empty() {
        "Tunnel failed to connect.".to_string()
    } else {
        inst.error_message.clone()
    };
    let is_not_found = msg.to_ascii_lowercase().contains("not found");
    let action_url = inst.tunnel_action_url.clone();
    let id_browse = inst.id.clone();
    let id_retry = inst.id.clone();

    Some(
        div()
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(9.0))
            .bg(p.red_soft)
            .border_1()
            .border_color(p.red_border)
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0))
                    .min_w_0()
                    .flex_1()
                    .text_size(gpui_kit::Rems(12.5 / 16.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.red)
                            .child("Tunnel Issue:"),
                    )
                    .child(div().text_color(p.text).child(msg)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(is_not_found, |this| {
                        this.child(action_btn(
                            "btn-banner-browse-ts",
                            "Choose tailscale.exe…",
                            Some(IconName::FolderOpen),
                            BtnVariant::Primary,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                let bridge = CoreBridge::global(cx).clone();
                                let inst_id = id_browse.clone();
                                bridge.pick_tailscale_exe_async(cx, move |picked, cx| {
                                    let Some(exe) = picked else {
                                        return;
                                    };
                                    let b2 = CoreBridge::global(cx).clone();
                                    let iid = inst_id.clone();
                                    b2.invoke(
                                        "latch:update-settings",
                                        vec![json!({
                                            "patch": { "tailscalePath": exe },
                                            "applyModeToExisting": false
                                        })],
                                        cx,
                                        move |_, cx| {
                                            let b3 = CoreBridge::global(cx).clone();
                                            b3.store.update(cx, |s, cx| {
                                                s.push_toast(
                                                    "Tailscale CLI path saved",
                                                    ToastKind::Success,
                                                    cx,
                                                );
                                            });
                                            b3.invoke_toast(
                                                "latch:restart-tunnel",
                                                vec![json!(iid)],
                                                None,
                                                cx,
                                            );
                                        },
                                    );
                                });
                            },
                        ))
                    })
                    .when(!action_url.is_empty(), |this| {
                        let url_c = action_url.clone();
                        this.child(action_btn(
                            "btn-banner-open-ts",
                            "Open Tailscale Enable Link",
                            Some(IconName::ExternalLink),
                            BtnVariant::Primary,
                            false,
                            true,
                            p,
                            move |_, _, cx| {
                                CoreBridge::global(cx).clone().invoke(
                                    "latch:open-external",
                                    vec![json!(url_c)],
                                    cx,
                                    |_, _| {},
                                );
                            },
                        ))
                    })
                    .child(action_btn(
                        "btn-banner-retry-tunnel",
                        "Retry",
                        Some(IconName::RefreshCw),
                        BtnVariant::Secondary,
                        false,
                        true,
                        p,
                        move |_, _, cx| {
                            CoreBridge::global(cx).clone().invoke_toast(
                                "latch:restart-tunnel",
                                vec![json!(id_retry)],
                                Some("Retrying tunnel…".to_string()),
                                cx,
                            );
                        },
                    )),
            )
            .into_any_element(),
    )
}

pub fn render_conn_bar(
    inst: &InstanceView,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let expanded = snap.conn_expanded;
    let conn_anim_rev = snap.conn_anim_rev;
    let conn_animating = snap.conn_animating;
    let show_ep_tok = snap.show_endpoint_token;
    let show_auth_tok = snap.show_auth_token;
    let folder_filter = snap.folder_filter.clone();
    let approval_menu_open = matches!(snap.open_popup, Some(OpenPopup::ApprovalModeMenu));
    let tunnel_menu_open = matches!(snap.open_popup, Some(OpenPopup::TunnelProviderMenu));

    let is_tailscale = inst.tunnel_provider.eq_ignore_ascii_case("tailscale");
    let is_turbo = inst.approval_mode.eq_ignore_ascii_case("turbo");
    let inst_running = inst.is_running();
    let ui_scale_factor = (snap.settings.ui_scale.clamp(85, 130) as f32) / 100.0;
    let summary_url = if !inst.mcp_url.is_empty() {
        mask_mcp_url(&inst.mcp_url)
    } else if is_tailscale {
        "Waiting for Tailscale Funnel URL…".to_string()
    } else {
        "Waiting for Cloudflare tunnel URL…".to_string()
    };

    let full_url_display = if inst.mcp_url.is_empty() {
        "Waiting for tunnel URL…".to_string()
    } else if show_ep_tok {
        inst.mcp_url.clone()
    } else {
        mask_mcp_url(&inst.mcp_url)
    };

    let token_display = if show_auth_tok {
        inst.auth_token.clone()
    } else {
        "••••••••••••••••••••".to_string()
    };

    let sorted = inst.sorted_folders();
    let multi_folder = sorted.ordered.len() > 1;

    // Clones for handlers
    let url_sum_copy = inst.mcp_url.clone();
    let name_sum_copy = inst.name.clone();
    let store_toggle = store.clone();
    let store_ap_badge = store.clone();

    let store_ep_eye = store.clone();
    let url_box_copy = inst.mcp_url.clone();
    let name_box_copy = inst.name.clone();

    let store_tok_eye = store.clone();
    let tok_copy = inst.auth_token.clone();
    let id_regen = inst.id.clone();

    let store_ap_menu = store.clone();
    let store_tun_menu = store.clone();
    let store_ts_guide = store.clone();
    let id_attach_chip = inst.id.clone();

    // Workspace chips
    let ws_chips: Vec<gpui_kit::AnyElement> = sorted
        .ordered
        .iter()
        .enumerate()
        .map(|(idx, folder)| {
            let is_disabled = sorted.disabled_set.contains(&folder.to_lowercase());
            let is_inactive = is_disabled || !inst_running;
            let is_primary = inst.project_dir.eq_ignore_ascii_case(folder);
            let is_filtered =
                !folder_filter.eq_ignore_ascii_case("all") && folder_filter.eq_ignore_ascii_case(folder);
            let label = folder_label(folder);

            let store_f = store.clone();
            let folder_f = folder.clone();
            let store_ctx = store.clone();
            let id_ctx = inst.id.clone();
            let folder_ctx = folder.clone();
            let folder_open = folder.clone();
            let id_rem = inst.id.clone();
            let folder_rem = folder.clone();
            let label_rem = label.clone();
            let store_rem = store.clone();

            div()
                .id(SharedString::from(format!("ws-chip-{idx}")))
                .h(px(26.0))
                .pl(px(8.0))
                .pr(px(5.0))
                .rounded(px(999.0))
                .bg(if is_filtered { p.selected_bg } else { p.surface_2 })
                .border_1()
                .border_color(if is_filtered {
                    p.selected_border
                } else {
                    p.border
                })
                .when(is_inactive, |this| this.opacity(0.58))
                .cursor_pointer()
                .hover(move |s| s.border_color(p.border_strong))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(gpui_kit::Rems(11.5 / 16.0))
                .text_color(if is_filtered { p.text } else { p.text_2 })
                .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let x: f32 = ev.position.x.into();
                    let y: f32 = ev.position.y.into();
                    store_ctx.update(cx, |s, cx| {
                        s.open_popup = Some(OpenPopup::FolderContext {
                            inst_id: id_ctx.clone(),
                            folder: folder_ctx.clone(),
                            x,
                            y,
                        });
                        cx.notify();
                    });
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    store_f.update(cx, |s, cx| s.select_folder_filter(folder_f.clone(), cx));
                    CoreBridge::global(cx).clone().refresh_intel_for_current(cx);
                })
                .child(
                    div()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(999.0))
                        .when(is_inactive, |this| {
                            this.border_1().border_color(p.muted)
                        })
                        .when(!is_inactive && is_primary, |this| this.bg(p.green))
                        .when(!is_inactive && !is_primary, |this| this.bg(p.accent)),
                )
                .child(label)
                .when(is_disabled, |this| {
                    this.child(
                        div()
                            .px(px(4.0))
                            .rounded(px(4.0))
                            .bg(p.surface)
                            .text_size(gpui_kit::Rems(9.5 / 16.0))
                            .text_color(p.muted)
                            .child("Off"),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("ws-chip-open-{idx}")))
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(px(999.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.muted)
                        .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            CoreBridge::global(cx).clone().invoke(
                                "latch:open-folder",
                                vec![json!(folder_open)],
                                cx,
                                |_, _| {},
                            );
                        })
                        .child(Icon::new(IconName::ExternalLink).size(icon_size_for_font(10.5))),
                )
                .when(multi_folder, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!("ws-chip-del-{idx}")))
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(999.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(p.muted)
                            .hover(move |s| s.bg(p.red_soft).text_color(p.red))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                store_rem.update(cx, |s, cx| {
                                    if s.folder_filter.eq_ignore_ascii_case(&folder_rem) {
                                        s.folder_filter = "all".to_string();
                                        cx.notify();
                                    }
                                });
                                CoreBridge::global(cx).clone().invoke_toast(
                                    "latch:remove-folder-from-instance",
                                    vec![json!({ "id": id_rem, "folderPath": folder_rem })],
                                    Some(format!("Detached \"{label_rem}\"")),
                                    cx,
                                );
                            })
                            .child(Icon::new(IconName::X).size(icon_size_for_font(10.5))),
                    )
                })
                .into_any_element()
        })
        .collect();

    // Always-allowed commands chips
    let allowed_chips: Vec<gpui_kit::AnyElement> = inst
        .allowed_commands
        .iter()
        .enumerate()
        .map(|(idx, pfx)| {
            let pfx_del = pfx.clone();
            let id_del = inst.id.clone();
            div()
                .id(SharedString::from(format!("allow-chip-{idx}")))
                .h(px(24.0))
                .pl(px(8.0))
                .pr(px(4.0))
                .rounded(px(999.0))
                .bg(p.surface_2)
                .border_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(gpui_kit::Rems(11.0 / 16.0))
                .text_color(p.text)
                .child(pfx.clone())
                .child(
                    div()
                        .id(SharedString::from(format!("allow-chip-x-{idx}")))
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(999.0))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.muted)
                        .hover(move |s| s.bg(p.red_soft).text_color(p.red))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            CoreBridge::global(cx).clone().invoke_toast(
                                "latch:remove-allowed-command",
                                vec![json!({ "id": id_del, "prefix": pfx_del })],
                                Some(format!("Removed \"{pfx_del}\" from always-allow list")),
                                cx,
                            );
                        })
                        .child(Icon::new(IconName::X).size(icon_size_for_font(10.0))),
                )
                .into_any_element()
        })
        .collect();

    let inst_id_ap = inst.id.clone();
    let inst_id_tun = inst.id.clone();

    div()
        .w_full()
        .rounded(px(10.0))
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .flex()
        .flex_col()
        .child(
            // Summary row
            div()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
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
                        .gap(px(7.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .h(px(26.0))
                                .pl(px(8.0))
                                .pr(px(4.0))
                                .rounded(px(6.0))
                                .bg(p.surface_2)
                                .border_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .max_w(px(340.0))
                                .child(
                                    div()
                                        .text_color(p.muted)
                                        .child(Icon::new(IconName::Link).size(icon_size_for_font(11.5))),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                                        .text_color(p.text_2)
                                        .child(summary_url),
                                )
                                .when(!url_sum_copy.is_empty(), |this| {
                                    this.child(icon_btn_xs(
                                        "btn-sum-copy-url",
                                        IconName::Copy,
                                        p,
                                        move |_, _, cx| {
                                            CoreBridge::global(cx).clone().invoke_toast(
                                                "latch:copy-text",
                                                vec![json!(url_sum_copy)],
                                                Some(format!(
                                                    "Copied MCP URL for \"{name_sum_copy}\""
                                                )),
                                                cx,
                                            );
                                        },
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(p.surface_2)
                                .border_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.muted)
                                .child("Port")
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(inst.port.to_string()),
                                ),
                        )
                        .child(
                            div()
                                .id("btn-sum-approval-badge")
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(if is_turbo { p.amber_soft } else { p.surface_2 })
                                .border_1()
                                .border_color(if is_turbo { p.amber_border } else { p.border })
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.border_color(if is_turbo {
                                        p.amber
                                    } else {
                                        p.border_strong
                                    })
                                })
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .font_weight(if is_turbo {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_turbo { p.amber } else { p.text_2 })
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    store_ap_badge.update(cx, |s, cx| {
                                        s.set_conn_expanded(true, cx);
                                    });
                                })
                                .child(Icon::new(IconName::Zap).size(icon_size_for_font(11.5)))
                                .child(approval_label(&inst.approval_mode)),
                        )
                        .child(
                            div()
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(p.surface_2)
                                .border_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.text_2)
                                .child(Icon::new(IconName::Globe).size(icon_size_for_font(11.5)))
                                .child(if is_tailscale {
                                    "Tailscale Funnel"
                                } else {
                                    "Cloudflare Tunnel"
                                }),
                        ),
                )
                .child(
                    div()
                        .id("btn-toggle-conn-config")
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .bg(if expanded { p.selected_bg } else { p.surface_2 })
                        .border_1()
                        .border_color(if expanded {
                            p.selected_border
                        } else {
                            p.border
                        })
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.surface_hover))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(gpui_kit::Rems(11.5 / 16.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            store_toggle.update(cx, |s, cx| {
                                let next = !s.conn_expanded;
                                s.set_conn_expanded(next, cx);
                            });
                        })
                        .child(Icon::new(IconName::SlidersHorizontal).size(icon_size_for_font(11.5)))
                        .child(if expanded { "Hide Config" } else { "Configure" })
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .size(icon_size_for_font(11.5)),
                        ),
                ),
        )
        .when(expanded || conn_animating, |this| {
            let drawer = div()
                .w_full()
                .border_t_1()
                .border_color(p.border)
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                    .child(
                        // MCP Endpoint URL row
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(field_caption("MCP ENDPOINT URL", p))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(30.0))
                                            .pl(px(10.0))
                                            .pr(px(4.0))
                                            .rounded(px(7.0))
                                            .bg(p.input_bg)
                                            .border_1()
                                            .border_color(p.border_strong)
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(gpui_kit::Rems(11.5 / 16.0))
                                                    .text_color(p.text)
                                                    .child(full_url_display),
                                            )
                                            .child(icon_btn_xs(
                                                "btn-eye-endpoint",
                                                if show_ep_tok {
                                                    IconName::EyeOff
                                                } else {
                                                    IconName::Eye
                                                },
                                                p,
                                                move |_, _, cx| {
                                                    store_ep_eye.update(cx, |s, cx| {
                                                        s.show_endpoint_token =
                                                            !s.show_endpoint_token;
                                                        cx.notify();
                                                    });
                                                },
                                            )),
                                    )
                                    .child(action_btn(
                                        "btn-copy-url-box",
                                        "Copy",
                                        Some(IconName::Copy),
                                        BtnVariant::Secondary,
                                        url_box_copy.is_empty(),
                                        false,
                                        p,
                                        move |_, _, cx| {
                                            CoreBridge::global(cx).clone().invoke_toast(
                                                "latch:copy-text",
                                                vec![json!(url_box_copy)],
                                                Some(format!(
                                                    "Copied MCP URL for \"{name_box_copy}\""
                                                )),
                                                cx,
                                            );
                                        },
                                    )),
                            ),
                    )
                    .child(
                        // 4-column meta row (Port, Auth Token, Approval Mode, Tunnel Provider)
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .flex_wrap()
                            .gap(px(10.0))
                            .child(
                                // Port
                                div()
                                    .w(px(90.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(field_caption("LOCAL PORT", p))
                                    .child(
                                        div()
                                            .h(px(30.0))
                                            .px(px(10.0))
                                            .rounded(px(7.0))
                                            .bg(p.input_bg)
                                            .border_1()
                                            .border_color(p.border)
                                            .flex()
                                            .items_center()
                                            .text_size(gpui_kit::Rems(12.0 / 16.0))
                                            .text_color(p.text)
                                            .child(inst.port.to_string()),
                                    ),
                            )
                            .child(
                                // Auth Token
                                div()
                                    .flex_1()
                                    .min_w(px(190.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(field_caption("AUTH TOKEN", p))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .h(px(30.0))
                                                    .pl(px(9.0))
                                                    .pr(px(4.0))
                                                    .rounded(px(7.0))
                                                    .bg(p.input_bg)
                                                    .border_1()
                                                    .border_color(p.border)
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(gpui_kit::Rems(11.5 / 16.0))
                                                            .text_color(p.text)
                                                            .child(token_display),
                                                    )
                                                    .child(icon_btn_xs(
                                                        "btn-eye-token",
                                                        if show_auth_tok {
                                                            IconName::EyeOff
                                                        } else {
                                                            IconName::Eye
                                                        },
                                                        p,
                                                        move |_, _, cx| {
                                                            store_tok_eye.update(cx, |s, cx| {
                                                                s.show_auth_token =
                                                                    !s.show_auth_token;
                                                                cx.notify();
                                                            });
                                                        },
                                                    )),
                                            )
                                            .child(icon_btn_xs(
                                                "btn-copy-auth-token",
                                                IconName::Copy,
                                                p,
                                                move |_, _, cx| {
                                                    CoreBridge::global(cx).clone().invoke_toast(
                                                        "latch:copy-text",
                                                        vec![json!(tok_copy)],
                                                        Some("Auth token copied".to_string()),
                                                        cx,
                                                    );
                                                },
                                            ))
                                            .child(icon_btn_xs(
                                                "btn-regen-auth-token",
                                                IconName::RefreshCw,
                                                p,
                                                move |_, _, cx| {
                                                    CoreBridge::global(cx).clone().invoke_toast(
                                                        "latch:regenerate-auth-token",
                                                        vec![json!(id_regen)],
                                                        Some("Auth token regenerated".to_string()),
                                                        cx,
                                                    );
                                                },
                                            )),
                                    ),
                            )
                            .child(
                                // Approval Mode selector
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w(px(175.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(field_caption("APPROVAL MODE", p))
                                    .child(
                                        div()
                                            .id("select-approval-mode")
                                            .h(px(30.0))
                                            .px(px(10.0))
                                            .rounded(px(7.0))
                                            .bg(if is_turbo { p.amber_soft } else { p.input_bg })
                                            .border_1()
                                            .border_color(if approval_menu_open {
                                                if is_turbo {
                                                    p.amber
                                                } else {
                                                    p.selected_border
                                                }
                                            } else if is_turbo {
                                                p.amber_border
                                            } else {
                                                p.border_strong
                                            })
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(gpui_kit::Rems(12.0 / 16.0))
                                            .font_weight(if is_turbo {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if is_turbo { p.amber } else { p.text })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                store_ap_menu.update(cx, |s, cx| {
                                                    s.open_popup = if matches!(
                                                        s.open_popup,
                                                        Some(OpenPopup::ApprovalModeMenu)
                                                    ) {
                                                        None
                                                    } else {
                                                        Some(OpenPopup::ApprovalModeMenu)
                                                    };
                                                    cx.notify();
                                                });
                                            })
                                            .child(approval_label(&inst.approval_mode))
                                            .child(Icon::new(IconName::ChevronDown).size(icon_size_for_font(12.0))),
                                    )
                                    .when(approval_menu_open, |this| {
                                        let modes = [
                                            ("default", "Default (Ask deletes/risky)"),
                                            ("auto", "Auto (Ask if not undoable)"),
                                            ("review", "Review (Ask every edit)"),
                                            ("turbo", "Turbo (Auto-approve all)"),
                                        ];
                                        this.child(
                                            deferred(
                                                div()
                                                    .id("pop-approval-mode")
                                                    .absolute()
                                                    .top(px(52.0))
                                                    .left(px(0.0))
                                                    .right(px(0.0))
                                                    .p(px(4.0))
                                                    .rounded(px(8.0))
                                                    .bg(p.surface)
                                                    .border_1()
                                                    .border_color(p.border_strong)
                                                    .shadow_lg()
                                                    .flex()
                                                    .flex_col()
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
                                                    .children(modes.into_iter().map(|(val, lbl)| {
                                                        let iid = inst_id_ap.clone();
                                                        let store_c = store.clone();
                                                        dropdown_item(
                                                            SharedString::from(format!(
                                                                "ap-opt-{val}"
                                                            )),
                                                            lbl,
                                                            if inst.approval_mode == val {
                                                                Some(IconName::Check)
                                                            } else {
                                                                None
                                                            },
                                                            false,
                                                            false,
                                                            p,
                                                            move |_, _, cx| {
                                                                store_c.update(cx, |s, cx| {
                                                                    s.open_popup = None;
                                                                    if let Some(inst) = s
                                                                        .instances
                                                                        .iter_mut()
                                                                        .find(|i| i.id == iid)
                                                                    {
                                                                        inst.approval_mode =
                                                                            val.to_string();
                                                                    }
                                                                    cx.notify();
                                                                });
                                                                CoreBridge::global(cx)
                                                                    .clone()
                                                                    .invoke_toast(
                                                                        "latch:set-approval-mode",
                                                                        vec![json!({
                                                                            "id": iid,
                                                                            "mode": val
                                                                        })],
                                                                        Some(format!(
                                                                            "Approval mode set to {val}"
                                                                        )),
                                                                        cx,
                                                                    );
                                                            },
                                                        )
                                                    })),
                                            )
                                            .with_priority(10),
                                        )
                                    }),
                            )
                            .child(
                                // Tunnel Provider selector + guide links
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w(px(185.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .child(field_caption("TUNNEL PROVIDER", p))
                                            .child(
                                                div()
                                                    .id("btn-ts-guide-link")
                                                    .cursor_pointer()
                                                    .text_size(gpui_kit::Rems(10.5 / 16.0))
                                                    .text_color(p.accent)
                                                    .hover(move |s| s.text_color(p.accent_hover))
                                                    .on_click(move |_, _, cx| {
                                                        cx.stop_propagation();
                                                        store_ts_guide.update(cx, |s, cx| {
                                                            s.open_modal(
                                                                ActiveModal::TailscaleGuide,
                                                                cx,
                                                            );
                                                        });
                                                    })
                                                    .child("Setup Guide ↗"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("select-tunnel-provider")
                                            .h(px(30.0))
                                            .px(px(10.0))
                                            .rounded(px(7.0))
                                            .bg(p.input_bg)
                                            .border_1()
                                            .border_color(if tunnel_menu_open {
                                                p.selected_border
                                            } else {
                                                p.border_strong
                                            })
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(gpui_kit::Rems(12.0 / 16.0))
                                            .text_color(p.text)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                store_tun_menu.update(cx, |s, cx| {
                                                    s.open_popup = if matches!(
                                                        s.open_popup,
                                                        Some(OpenPopup::TunnelProviderMenu)
                                                    ) {
                                                        None
                                                    } else {
                                                        Some(OpenPopup::TunnelProviderMenu)
                                                    };
                                                    cx.notify();
                                                });
                                            })
                                            .child(if is_tailscale {
                                                "Tailscale Funnel (Permanent)"
                                            } else {
                                                "Cloudflare Quick Tunnel"
                                            })
                                            .child(Icon::new(IconName::ChevronDown).size(icon_size_for_font(12.0))),
                                    )
                                    .when(tunnel_menu_open, |this| {
                                        let opts = [
                                            ("cloudflare", "Cloudflare Quick Tunnel"),
                                            ("tailscale", "Tailscale Funnel (Permanent)"),
                                        ];
                                        this.child(
                                            deferred(
                                                div()
                                                    .id("pop-tunnel-provider")
                                                    .absolute()
                                                    .top(px(52.0))
                                                    .left(px(0.0))
                                                    .right(px(0.0))
                                                    .p(px(4.0))
                                                    .rounded(px(8.0))
                                                    .bg(p.surface)
                                                    .border_1()
                                                    .border_color(p.border_strong)
                                                    .shadow_lg()
                                                    .flex()
                                                    .flex_col()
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
                                                    .children(opts.into_iter().map(|(val, lbl)| {
                                                        let iid = inst_id_tun.clone();
                                                        let store_c = store.clone();
                                                        let active =
                                                            (val == "tailscale") == is_tailscale;
                                                        dropdown_item(
                                                            SharedString::from(format!(
                                                                "tun-opt-{val}"
                                                            )),
                                                            lbl,
                                                            if active {
                                                                Some(IconName::Check)
                                                            } else {
                                                                None
                                                            },
                                                            false,
                                                            false,
                                                            p,
                                                            move |_, _, cx| {
                                                                store_c.update(cx, |s, cx| {
                                                                    s.open_popup = None;
                                                                    if let Some(inst) = s
                                                                        .instances
                                                                        .iter_mut()
                                                                        .find(|i| i.id == iid)
                                                                    {
                                                                        inst.tunnel_provider =
                                                                            val.to_string();
                                                                    }
                                                                    cx.notify();
                                                                });
                                                                CoreBridge::global(cx)
                                                                    .clone()
                                                                    .invoke_toast(
                                                                        "latch:set-tunnel-provider",
                                                                        vec![json!({
                                                                            "id": iid,
                                                                            "provider": val
                                                                        })],
                                                                        Some(format!(
                                                                            "Switched tunnel provider to {val}"
                                                                        )),
                                                                        cx,
                                                                    );
                                                            },
                                                        )
                                                    })),
                                            )
                                            .with_priority(10),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        // Attached Workspaces strip
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(field_caption("ATTACHED WORKSPACES", p))
                            .children(ws_chips)
                            .child(
                                div()
                                    .id("btn-ws-attach-chip")
                                    .h(px(26.0))
                                    .px(px(9.0))
                                    .rounded(px(999.0))
                                    .bg(p.surface_2)
                                    .border_1()
                                    .border_color(p.border_strong)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(gpui_kit::Rems(11.5 / 16.0))
                                    .text_color(p.text_2)
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        CoreBridge::global(cx)
                                            .clone()
                                            .pick_and_attach_folder(id_attach_chip.clone(), cx);
                                    })
                                    .child("+ Attach Folder"),
                            ),
                    )
                    .when(!allowed_chips.is_empty(), |this| {
                        this.child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(field_caption("ALWAYS-ALLOWED COMMANDS", p))
                                .children(allowed_chips),
                        )
                    });

            let ws_count = sorted.ordered.len();
            let allowed_count = inst.allowed_commands.len();
            if conn_animating {
                let extra_ws_rows = (ws_count.saturating_sub(4) / 4) as f32;
                let allowed_h = if allowed_count == 0 {
                    0.0
                } else {
                    38.0 + ((allowed_count.saturating_sub(5) / 5) as f32) * 30.0
                };
                let target_h =
                    (182.0 * ui_scale_factor + extra_ws_rows * 32.0 + allowed_h).clamp(160.0, 380.0);
                let (from_h, to_h, from_op, to_op) = if expanded {
                    (0.0, target_h, 0.0, 1.0)
                } else {
                    (target_h, 0.0, 1.0, 0.0)
                };
                this.child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .child(drawer)
                        .with_animation(
                            SharedString::from(format!("conn-drawer-anim-{conn_anim_rev}")),
                            Animation::new(Duration::from_millis(240)).with_easing(|t| {
                                let t = t.clamp(0.0, 1.0);
                                1.0 - (1.0 - t).powi(3)
                            }),
                            move |el, delta| {
                                el.max_h(px(from_h + (to_h - from_h) * delta))
                                    .opacity(from_op + (to_op - from_op) * delta)
                            },
                        ),
                )
            } else {
                this.child(drawer)
            }
        })
}
