use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    deferred, div, prelude::FluentBuilder as _, px, App, Entity, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, StatefulInteractiveElement, Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::models::{folder_label, DotState, InstanceView};
use crate::state::{ActiveModal, AppStore, OpenPopup, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{
    action_btn, dropdown_item, dropdown_sep, icon_btn_xs, icon_size_for_font, status_dot,
    BtnVariant,
};

pub fn render_workspace_header(
    inst: &InstanceView,
    store: &Entity<AppStore>,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let sorted = inst.sorted_folders();
    let viewed_folder = snap.viewed_folder_path(inst);
    let is_all_multi = snap.folder_filter.eq_ignore_ascii_case("all") && sorted.ordered.len() > 1;

    let path_display = if is_all_multi {
        let disabled_part = if !sorted.disabled.is_empty() {
            format!(" ({} disabled)", sorted.disabled.len())
        } else {
            String::new()
        };
        let names = sorted
            .active
            .iter()
            .map(|f| folder_label(f))
            .collect::<Vec<_>>()
            .join(", ");
        let plural = if sorted.active.len() == 1 { "" } else { "s" };
        let state_word = if inst.is_running() {
            "active"
        } else {
            "inactive"
        };
        format!(
            "{} {state_word} folder{plural}{disabled_part} · {names}",
            sorted.active.len()
        )
    } else {
        viewed_folder.clone()
    };

    let git_info = inst.git_for_folder(&viewed_folder).cloned().or_else(|| {
        if snap.intel_cache.folder.eq_ignore_ascii_case(&viewed_folder) {
            snap.intel_cache.git.clone()
        } else {
            None
        }
    });

    let now_ms = AppStore::now_unix_ms();
    let live_activity = inst.live_activity.as_ref().and_then(|act| {
        if act.active && now_ms.saturating_sub(act.ts) < 120_000 {
            let raw = if !act.detail.is_empty() {
                format!("{}: {}", act.tool, act.detail)
            } else {
                format!("Running {}…", act.tool)
            };
            let single_line = raw
                .replace(['\r', '\n', '\t'], " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            Some(single_line)
        } else {
            None
        }
    });

    let is_running = inst.is_running();
    let dot = inst.dot_state();
    let status_text = if inst.server_status == "online" && inst.tunnel_status == "online" {
        "Server Online · Tunnel Online".to_string()
    } else if !is_running {
        "Server Offline".to_string()
    } else {
        format!(
            "Server: {} · Tunnel: {}",
            inst.server_status, inst.tunnel_status
        )
    };

    let (cluster_bg, cluster_border, cluster_fg) = match dot {
        DotState::Online => (p.green_soft, p.green_border, p.green),
        DotState::Connecting => (p.amber_soft, p.amber_border, p.amber),
        DotState::Error => (p.red_soft, p.red_border, p.red),
        DotState::Offline => (p.surface_2, p.border, p.muted),
    };

    let is_tailscale = inst.tunnel_provider.eq_ignore_ascii_case("tailscale");
    let copied_flash = snap.copied_url_flash;
    let overflow_open = matches!(snap.open_popup, Some(OpenPopup::HeaderOverflow));

    // Action clones
    let inst_id = inst.id.clone();
    let inst_name = inst.name.clone();
    let mcp_url = inst.mcp_url.clone();

    let store_ren = store.clone();
    let id_ren = inst_id.clone();

    let path_exp = viewed_folder.clone();
    let path_term = viewed_folder.clone();
    let path_code = viewed_folder.clone();

    let id_run = inst_id.clone();
    let id_resync = inst_id.clone();

    let store_copy = store.clone();
    let url_copy = mcp_url.clone();
    let name_copy = inst_name.clone();

    let store_over = store.clone();

    // Overflow items
    let store_m_ren = store.clone();
    let id_m_ren = inst_id.clone();
    let store_m_att = store.clone();
    let id_m_att = inst_id.clone();
    let store_m_ctx = store.clone();
    let store_m_rst = store.clone();
    let id_m_rst = inst_id.clone();
    let store_m_tok = store.clone();
    let id_m_tok = inst_id.clone();
    let store_m_tun = store.clone();
    let id_m_tun = inst_id.clone();
    let store_m_rot = store.clone();
    let id_m_rot = inst_id.clone();
    let store_m_del = store.clone();
    let id_m_del = inst_id.clone();

    div()
        .relative()
        .w_full()
        .flex()
        .items_start()
        .justify_between()
        .flex_wrap()
        .gap(px(12.0))
        .child(
            // Left: Title + Status + Git + Path + Quick Launchers + Live Activity
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .min_w(px(220.0))
                .flex_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(17.0 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(inst_name),
                        )
                        .child(icon_btn_xs(
                            "btn-hdr-rename",
                            IconName::Pencil,
                            p,
                            move |_, _, cx| {
                                store_ren.update(cx, |s, cx| {
                                    s.open_modal(
                                        ActiveModal::RenameInstance {
                                            inst_id: id_ren.clone(),
                                        },
                                        cx,
                                    );
                                });
                            },
                        ))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(999.0))
                                .bg(cluster_bg)
                                .border_1()
                                .border_color(cluster_border)
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(gpui_kit::Rems(11.0 / 16.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(cluster_fg)
                                .child(status_dot(dot, p))
                                .child(status_text),
                        )
                        .when_some(git_info.filter(|g| g.is_repo), |this, g| {
                            let dirty = g.dirty_count > 0;
                            let label = if dirty {
                                format!("{} · {} modified", g.branch, g.dirty_count)
                            } else {
                                g.branch
                            };
                            this.child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(6.0))
                                    .bg(if dirty { p.amber_soft } else { p.surface_2 })
                                    .border_1()
                                    .border_color(if dirty { p.amber_border } else { p.border })
                                    .text_size(gpui_kit::Rems(11.0 / 16.0))
                                    .text_color(if dirty { p.amber } else { p.text_2 })
                                    .child(label),
                            )
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(4.0))
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(p.surface)
                                .border_1()
                                .border_color(p.border)
                                .text_size(gpui_kit::Rems(11.5 / 16.0))
                                .text_color(p.text_2)
                                .max_w(px(460.0))
                                .truncate()
                                .child(path_display),
                        )
                        .child(icon_btn_xs(
                            "btn-hdr-explorer",
                            IconName::Folder,
                            p,
                            move |_, _, cx| {
                                CoreBridge::global(cx).clone().invoke(
                                    "latch:open-folder",
                                    vec![json!(path_exp)],
                                    cx,
                                    |_, _| {},
                                );
                            },
                        ))
                        .child(icon_btn_xs(
                            "btn-hdr-terminal",
                            IconName::Terminal,
                            p,
                            move |_, _, cx| {
                                CoreBridge::global(cx).clone().invoke(
                                    "latch:open-terminal",
                                    vec![json!(path_term)],
                                    cx,
                                    |_, _| {},
                                );
                            },
                        ))
                        .child(icon_btn_xs(
                            "btn-hdr-vscode",
                            IconName::Code,
                            p,
                            move |_, _, cx| {
                                CoreBridge::global(cx).clone().invoke(
                                    "latch:open-vscode",
                                    vec![json!(path_code)],
                                    cx,
                                    |_, _| {},
                                );
                            },
                        ))
                        .when_some(live_activity, |this, act_label| {
                            this.child(
                                div()
                                    .ml(px(4.0))
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .max_w(px(320.0))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .rounded(px(999.0))
                                    .bg(p.accent_soft)
                                    .border_1()
                                    .border_color(p.accent_border)
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(gpui_kit::Rems(11.0 / 16.0))
                                    .text_color(p.accent)
                                    .child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .flex_shrink_0()
                                            .rounded(px(999.0))
                                            .bg(p.accent),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(act_label),
                                    ),
                            )
                        }),
                ),
        )
        .child(
            // Right: Start/Stop, Re-sync, Copy MCP URL, Overflow Menu
            div()
                .relative()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(action_btn(
                    "btn-hdr-run",
                    if is_running { "Stop" } else { "Start" },
                    Some(if is_running {
                        IconName::Square
                    } else {
                        IconName::Play
                    }),
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        let ch = if is_running {
                            "latch:stop-instance"
                        } else {
                            "latch:start-instance"
                        };
                        CoreBridge::global(cx)
                            .clone()
                            .invoke_toast(ch, vec![json!(id_run)], None, cx);
                    },
                ))
                .child(action_btn(
                    "btn-hdr-resync",
                    if is_tailscale { "Re-sync" } else { "New Link" },
                    Some(IconName::RefreshCw),
                    BtnVariant::Secondary,
                    !is_running,
                    false,
                    p,
                    move |_, _, cx| {
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:restart-tunnel",
                            vec![json!(id_resync)],
                            Some("Refreshing tunnel…".to_string()),
                            cx,
                        );
                    },
                ))
                .child(action_btn(
                    "btn-hdr-copy-url",
                    if copied_flash { "Copied" } else { "Copy MCP URL" },
                    Some(if copied_flash {
                        IconName::Check
                    } else {
                        IconName::Copy
                    }),
                    BtnVariant::Primary,
                    mcp_url.is_empty(),
                    false,
                    p,
                    move |_, _, cx| {
                        store_copy.update(cx, |s, cx| s.flash_copied_url(cx));
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:copy-text",
                            vec![json!(url_copy)],
                            Some(format!("Copied MCP URL for \"{name_copy}\"")),
                            cx,
                        );
                    },
                ))
                .child(
                    div()
                        .id("btn-hdr-overflow")
                        .w(px(32.0))
                        .h(px(32.0))
                        .rounded(px(7.0))
                        .bg(if overflow_open {
                            p.surface_hover
                        } else {
                            p.surface_2
                        })
                        .border_1()
                        .border_color(p.border_strong)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(p.text_2)
                        .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            store_over.update(cx, |s, cx| {
                                s.open_popup = if matches!(s.open_popup, Some(OpenPopup::HeaderOverflow)) {
                                    None
                                } else {
                                    Some(OpenPopup::HeaderOverflow)
                                };
                                cx.notify();
                            });
                        })
                        .child(Icon::new(IconName::Ellipsis).size(icon_size_for_font(13.0))),
                )
                .when(overflow_open, |this| {
                    this.child(
                        deferred(
                            div()
                                .id("hdr-overflow-popup")
                                .absolute()
                                .top(px(36.0))
                                .right(px(0.0))
                                .w(px(230.0))
                                .p(px(5.0))
                                .rounded(px(9.0))
                                .bg(p.surface)
                                .border_1()
                                .border_color(p.border_strong)
                                .shadow_lg()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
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
                            .child(dropdown_item(
                                "ho-rename",
                                "Rename Instance…",
                                Some(IconName::Pencil),
                                false,
                                false,
                                p,
                                move |_, _, cx| {
                                    store_m_ren.update(cx, |s, cx| {
                                        s.open_modal(
                                            ActiveModal::RenameInstance {
                                                inst_id: id_m_ren.clone(),
                                            },
                                            cx,
                                        );
                                    });
                                },
                            ))
                            .child(dropdown_item(
                                "ho-attach",
                                "Attach Workspace Folder…",
                                Some(IconName::FolderPlus),
                                false,
                                false,
                                p,
                                move |_, _, cx| {
                                    store_m_att.update(cx, |s, cx| {
                                        s.open_popup = None;
                                        cx.notify();
                                    });
                                    CoreBridge::global(cx)
                                        .clone()
                                        .pick_and_attach_folder(id_m_att.clone(), cx);
                                },
                            ))
                            .child(dropdown_item(
                                "ho-ctx-settings",
                                "Context Settings",
                                Some(IconName::SlidersHorizontal),
                                false,
                                false,
                                p,
                                move |_, _, cx| {
                                    store_m_ctx.update(cx, |s, cx| {
                                        s.open_modal(
                                            ActiveModal::Settings {
                                                tab: "context".to_string(),
                                            },
                                            cx,
                                        );
                                    });
                                },
                            ))
                            .child(dropdown_item(
                                "ho-reset-ctx",
                                "Reset All Context Counters",
                                Some(IconName::RotateCcw),
                                false,
                                false,
                                p,
                                move |_, _, cx| {
                                    store_m_rst.update(cx, |s, cx| {
                                        s.open_popup = None;
                                        cx.notify();
                                    });
                                    CoreBridge::global(cx).clone().invoke_toast(
                                        "latch:reset-context-meter",
                                        vec![json!({ "id": id_m_rst, "conversationId": "" })],
                                        Some("Reset all context counters".to_string()),
                                        cx,
                                    );
                                },
                            ))
                            .child(dropdown_sep(p))
                            .child(dropdown_item(
                                "ho-regen-token",
                                "Regenerate Auth Token…",
                                Some(IconName::RefreshCw),
                                false,
                                false,
                                p,
                                move |_, _, cx| {
                                    store_m_tok.update(cx, |s, cx| {
                                        s.open_popup = None;
                                        cx.notify();
                                    });
                                    CoreBridge::global(cx).clone().invoke_toast(
                                        "latch:regenerate-auth-token",
                                        vec![json!(id_m_tok)],
                                        Some("Auth token regenerated — copy updated MCP URL".to_string()),
                                        cx,
                                    );
                                },
                            ))
                            .child(dropdown_item(
                                "ho-new-tunnel",
                                if is_tailscale {
                                    "Re-sync Tailscale Funnel"
                                } else {
                                    "New Cloudflare Link"
                                },
                                Some(IconName::Globe),
                                false,
                                !is_running,
                                p,
                                move |_, _, cx| {
                                    store_m_tun.update(cx, |s, cx| {
                                        s.open_popup = None;
                                        cx.notify();
                                    });
                                    CoreBridge::global(cx).clone().invoke_toast(
                                        "latch:restart-tunnel",
                                        vec![json!(id_m_tun)],
                                        Some("Refreshing tunnel…".to_string()),
                                        cx,
                                    );
                                },
                            ))
                            .when(is_tailscale, |this| {
                                this.child(dropdown_item(
                                    "ho-rotate-ts",
                                    "Rotate Tailscale URL Path…",
                                    Some(IconName::Shield),
                                    false,
                                    false,
                                    p,
                                    move |_, _, cx| {
                                        store_m_rot.update(cx, |s, cx| {
                                            s.open_popup = None;
                                            s.push_toast(
                                                "Rotating Tailscale URL path…",
                                                ToastKind::Info,
                                                cx,
                                            );
                                        });
                                        CoreBridge::global(cx).clone().invoke_toast(
                                            "latch:rotate-tailscale-path",
                                            vec![json!({ "instanceId": id_m_rot })],
                                            Some("Tailscale URL path rotated — copy updated MCP URL".to_string()),
                                            cx,
                                        );
                                    },
                                ))
                            })
                            .child(dropdown_sep(p))
                            .child(dropdown_item(
                                "ho-delete",
                                "Delete Instance…",
                                Some(IconName::Trash),
                                true,
                                false,
                                p,
                                move |_, _, cx| {
                                    store_m_del.update(cx, |s, cx| {
                                        s.open_modal(
                                            ActiveModal::DeleteInstance {
                                                inst_id: id_m_del.clone(),
                                            },
                                            cx,
                                        );
                                    });
                                },
                            )),
                        )
                        .with_priority(10),
                    )
                }),
        )
}
