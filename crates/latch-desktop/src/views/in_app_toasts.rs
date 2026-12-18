use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    deferred, div, ease_out_quint, px, Animation, AnimationExt as _, App, Entity, FontWeight,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, SharedString, Size,
    Styled,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::models::folder_label;
use crate::state::{ActiveModal, AppStore, OpenPopup, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{dropdown_item, dropdown_sep, icon_size_for_font, status_dot};

/// Floating folder context menu (triggered by right-click or `...` button on any folder row/chip).
pub fn render_folder_context_menu(
    store: &Entity<AppStore>,
    viewport: Size<Pixels>,
    cx: &App,
) -> Option<gpui_kit::AnyElement> {
    let snap = store.read(cx);
    let (inst_id, folder, x, y) = match &snap.open_popup {
        Some(OpenPopup::FolderContext {
            inst_id,
            folder,
            x,
            y,
        }) => (inst_id.clone(), folder.clone(), *x, *y),
        _ => return None,
    };
    let inst = snap.instance_by_id(&inst_id)?;
    let p = *LatchPalette::global(cx);

    let sorted = inst.sorted_folders();
    let lower = folder.to_lowercase();
    let inst_running = inst.is_running();
    let is_disabled = sorted.disabled_set.contains(&lower);
    let is_inactive = is_disabled || !inst_running;
    let is_primary = inst.project_dir.to_lowercase() == lower;
    let can_disable = is_disabled || sorted.active.len() > 1;
    let can_remove = sorted.ordered.len() > 1;
    let label = folder_label(&folder);

    let vw: f32 = viewport.width.into();
    let vh: f32 = viewport.height.into();
    let max_x = (vw - 244.0).max(8.0);
    let max_y = (vh - 360.0).max(42.0);
    let left_px = x.clamp(8.0, max_x);
    let top_px = y.clamp(42.0, max_y);

    let store_conv = store.clone();
    let id_conv = inst_id.clone();
    let f_conv = folder.clone();

    let store_rule = store.clone();
    let f_rule = folder.clone();

    let store_instr = store.clone();
    let id_instr = inst_id.clone();
    let f_instr = folder.clone();

    let store_exp = store.clone();
    let f_exp = folder.clone();

    let store_code = store.clone();
    let f_code = folder.clone();

    let store_term = store.clone();
    let f_term = folder.clone();

    let store_copy = store.clone();
    let f_copy = folder.clone();
    let lbl_copy = label.clone();

    let store_prim = store.clone();
    let id_prim = inst_id.clone();
    let f_prim = folder.clone();
    let lbl_prim = label.clone();

    let store_tog = store.clone();
    let id_tog = inst_id.clone();
    let f_tog = folder.clone();
    let lbl_tog = label.clone();

    let store_rem = store.clone();
    let id_rem = inst_id.clone();
    let f_rem = folder.clone();
    let lbl_rem = label.clone();

    Some(
        deferred(
            div()
                .id("floating-folder-ctx-menu")
                .absolute()
                .left(px(left_px))
                .top(px(top_px))
                .w(px(232.0))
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
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .mb(px(2.0))
                    .border_b_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(gpui_kit::Rems(12.0 / 16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child(label),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(999.0))
                            .bg(if is_inactive { p.surface_2 } else { p.green_soft })
                            .text_size(gpui_kit::Rems(10.0 / 16.0))
                            .text_color(if is_inactive { p.muted } else { p.green })
                            .child(if is_disabled {
                                "Disabled"
                            } else if !inst_running {
                                "Inactive"
                            } else {
                                "Active"
                            }),
                    ),
            )
            .child(dropdown_item(
                "fctx-conv",
                "New Conversation…",
                Some(IconName::MessageSquarePlus),
                false,
                false,
                p,
                move |_, _, cx| {
                    store_conv.update(cx, |s, cx| {
                        s.open_modal(
                            ActiveModal::NewConversation {
                                inst_id: id_conv.clone(),
                                folder: f_conv.clone(),
                            },
                            cx,
                        );
                    });
                },
            ))
            .child(dropdown_item(
                "fctx-rule",
                "Create / Edit Rule…",
                Some(IconName::FilePlus),
                false,
                false,
                p,
                move |_, _, cx| {
                    store_rule.update(cx, |s, cx| {
                        s.open_modal(
                            ActiveModal::RuleEditor {
                                folder: f_rule.clone(),
                                file_name: "AGENTS.md".to_string(),
                            },
                            cx,
                        );
                    });
                },
            ))
            .child(dropdown_item(
                "fctx-instr",
                "New Instruction…",
                Some(IconName::FileText),
                false,
                false,
                p,
                move |_, _, cx| {
                    store_instr.update(cx, |s, cx| {
                        s.open_modal(
                            ActiveModal::InstanceInstruction {
                                inst_id: id_instr.clone(),
                                instr_id: None,
                                folder: f_instr.clone(),
                            },
                            cx,
                        );
                    });
                },
            ))
            .child(dropdown_sep(p))
            .child(dropdown_item(
                "fctx-explorer",
                "Open in Explorer",
                Some(IconName::Folder),
                false,
                false,
                p,
                move |_, _, cx| {
                    store_exp.update(cx, |s, cx| {
                        s.open_popup = None;
                        cx.notify();
                    });
                    CoreBridge::global(cx)
                        .clone()
                        .invoke("latch:open-folder", vec![json!(f_exp)], cx, |_, _| {});
                },
            ))
            .child(dropdown_item(
                "fctx-vscode",
                "Open in VS Code",
                Some(IconName::Code),
                false,
                false,
                p,
                move |_, _, cx| {
                    store_code.update(cx, |s, cx| {
                        s.open_popup = None;
                        cx.notify();
                    });
                    CoreBridge::global(cx)
                        .clone()
                        .invoke("latch:open-vscode", vec![json!(f_code)], cx, |_, _| {});
                },
            ))
            .child(dropdown_item(
                "fctx-term",
                "Open Terminal Here",
                Some(IconName::Terminal),
                false,
                false,
                p,
                move |_, _, cx| {
                    store_term.update(cx, |s, cx| {
                        s.open_popup = None;
                        cx.notify();
                    });
                    CoreBridge::global(cx).clone().invoke(
                        "latch:open-terminal",
                        vec![json!(f_term)],
                        cx,
                        |_, _| {},
                    );
                },
            ))
            .child(dropdown_item(
                "fctx-copy",
                "Copy Folder Path",
                Some(IconName::Copy),
                false,
                false,
                p,
                move |_, _, cx| {
                    store_copy.update(cx, |s, cx| {
                        s.open_popup = None;
                        cx.notify();
                    });
                    CoreBridge::global(cx).clone().invoke_toast(
                        "latch:copy-text",
                        vec![json!(f_copy)],
                        Some(format!("Copied path for \"{lbl_copy}\"")),
                        cx,
                    );
                },
            ))
            .child(dropdown_sep(p))
            .child(dropdown_item(
                "fctx-primary",
                if is_primary && !is_disabled {
                    "Primary Workspace Root"
                } else {
                    "Set as Primary Root"
                },
                Some(IconName::CircleCheck),
                false,
                is_primary && !is_disabled,
                p,
                move |_, _, cx| {
                    store_prim.update(cx, |s, cx| {
                        s.open_popup = None;
                        cx.notify();
                    });
                    CoreBridge::global(cx).clone().invoke_toast(
                        "latch:set-active-folder",
                        vec![json!({ "id": id_prim, "folderPath": f_prim })],
                        Some(format!("Set \"{lbl_prim}\" as primary root")),
                        cx,
                    );
                },
            ))
            .child(dropdown_item(
                "fctx-toggle",
                if is_disabled {
                    "Enable Folder in MCP"
                } else {
                    "Disable Folder"
                },
                Some(if is_disabled {
                    IconName::Play
                } else {
                    IconName::Ban
                }),
                false,
                !can_disable,
                p,
                move |_, _, cx| {
                    store_tog.update(cx, |s, cx| {
                        s.open_popup = None;
                        cx.notify();
                    });
                    CoreBridge::global(cx).clone().invoke_toast(
                        "latch:set-folder-enabled",
                        vec![json!({
                            "id": id_tog,
                            "folderPath": f_tog,
                            "enabled": is_disabled
                        })],
                        Some(if is_disabled {
                            format!("Enabled \"{lbl_tog}\" in MCP")
                        } else {
                            format!("Disabled \"{lbl_tog}\" (excluded from MCP)")
                        }),
                        cx,
                    );
                },
            ))
            .child(dropdown_item(
                "fctx-remove",
                "Remove Folder",
                Some(IconName::Trash),
                true,
                !can_remove,
                p,
                move |_, _, cx| {
                    store_rem.update(cx, |s, cx| {
                        s.open_popup = None;
                        if s.folder_filter.eq_ignore_ascii_case(&f_rem) {
                            s.folder_filter = "all".to_string();
                        }
                        cx.notify();
                    });
                    CoreBridge::global(cx).clone().invoke_toast(
                        "latch:remove-folder-from-instance",
                        vec![json!({ "id": id_rem, "folderPath": f_rem })],
                        Some(format!("Removed \"{lbl_rem}\"")),
                        cx,
                    );
                },
            ))
                .with_animation(
                    SharedString::from(format!("fctx-anim-{inst_id}-{folder}")),
                    Animation::new(Duration::from_millis(130)).with_easing(ease_out_quint()),
                    |el, delta| el.opacity(delta).mt(px((1.0 - delta) * 6.0)),
                ),
        )
        .with_priority(15)
        .into_any_element(),
    )
}

/// Floating instance context menu (triggered by right-click or `...` button on any sidebar instance row).
pub fn render_instance_context_menu(
    store: &Entity<AppStore>,
    viewport: Size<Pixels>,
    cx: &App,
) -> Option<gpui_kit::AnyElement> {
    let snap = store.read(cx);
    let (inst_id, x, y) = match &snap.open_popup {
        Some(OpenPopup::InstanceMenu { inst_id, x, y }) => (inst_id.clone(), *x, *y),
        _ => return None,
    };
    let inst = snap.instance_by_id(&inst_id)?;
    let p = *LatchPalette::global(cx);

    let inst_name = inst.name.clone();
    let is_running = inst.is_running();
    let dot = inst.dot_state();
    let port = inst.port;
    let mcp_url = inst.mcp_url.clone();
    let proj_dir = inst.project_dir.clone();

    let vw: f32 = viewport.width.into();
    let vh: f32 = viewport.height.into();
    let max_x = (vw - 236.0).max(8.0);
    let max_y = (vh - 240.0).max(42.0);
    let left_px = x.clamp(8.0, max_x);
    let top_px = y.clamp(42.0, max_y);

    let store_ren = store.clone();
    let id_ren = inst_id.clone();

    let store_copy = store.clone();
    let name_copy = inst_name.clone();

    let store_open = store.clone();

    let store_toggle = store.clone();
    let id_toggle = inst_id.clone();

    let store_del = store.clone();
    let id_del = inst_id.clone();

    Some(
        deferred(
            div()
                .id("floating-instance-ctx-menu")
                .absolute()
                .left(px(left_px))
                .top(px(top_px))
                .w(px(224.0))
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
                .child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .mb(px(2.0))
                        .border_b_1()
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(status_dot(dot, p))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(gpui_kit::Rems(12.0 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(inst_name),
                                ),
                        )
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                .text_color(p.muted)
                                .flex_shrink_0()
                                .child(format!(":{port}")),
                        ),
                )
                .child(dropdown_item(
                    "ictx-ren",
                    "Rename Instance…",
                    Some(IconName::Pencil),
                    false,
                    false,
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
                .child(dropdown_item(
                    "ictx-copy",
                    "Copy MCP URL",
                    Some(IconName::Copy),
                    false,
                    mcp_url.is_empty(),
                    p,
                    move |_, _, cx| {
                        store_copy.update(cx, |s, cx| {
                            s.open_popup = None;
                            cx.notify();
                        });
                        CoreBridge::global(cx).clone().invoke_toast(
                            "latch:copy-text",
                            vec![json!(mcp_url)],
                            Some(format!("Copied MCP URL for \"{name_copy}\"")),
                            cx,
                        );
                    },
                ))
                .child(dropdown_item(
                    "ictx-open",
                    "Open Active Folder",
                    Some(IconName::FolderOpen),
                    false,
                    proj_dir.is_empty(),
                    p,
                    move |_, _, cx| {
                        store_open.update(cx, |s, cx| {
                            s.open_popup = None;
                            cx.notify();
                        });
                        CoreBridge::global(cx).clone().invoke(
                            "latch:open-folder",
                            vec![json!(proj_dir)],
                            cx,
                            |_, _| {},
                        );
                    },
                ))
                .child(dropdown_item(
                    "ictx-toggle",
                    if is_running {
                        "Stop Instance"
                    } else {
                        "Start Instance"
                    },
                    Some(if is_running {
                        IconName::Square
                    } else {
                        IconName::Play
                    }),
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_toggle.update(cx, |s, cx| {
                            s.open_popup = None;
                            cx.notify();
                        });
                        let channel = if is_running {
                            "latch:stop-instance"
                        } else {
                            "latch:start-instance"
                        };
                        CoreBridge::global(cx).clone().invoke_toast(
                            channel,
                            vec![json!(id_toggle)],
                            None,
                            cx,
                        );
                    },
                ))
                .child(dropdown_sep(p))
                .child(dropdown_item(
                    "ictx-del",
                    "Delete Instance…",
                    Some(IconName::Trash),
                    true,
                    false,
                    p,
                    move |_, _, cx| {
                        store_del.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::DeleteInstance {
                                    inst_id: id_del.clone(),
                                },
                                cx,
                            );
                        });
                    },
                ))
                .with_animation(
                    SharedString::from(format!("ictx-anim-{inst_id}")),
                    Animation::new(Duration::from_millis(130)).with_easing(ease_out_quint()),
                    |el, delta| el.opacity(delta).mt(px((1.0 - delta) * 6.0)),
                ),
        )
        .with_priority(15)
        .into_any_element(),
    )
}

/// Bottom-right subtle in-window feedback toast stack (Copied, Saved, Errors).
pub fn render_in_app_toasts(store: &Entity<AppStore>, cx: &App) -> Option<gpui_kit::AnyElement> {
    let snap = store.read(cx);
    if snap.in_app_toasts.is_empty() {
        return None;
    }
    let p = *LatchPalette::global(cx);
    let items: Vec<gpui_kit::AnyElement> = snap
        .in_app_toasts
        .iter()
        .map(|t| {
            let (icon, accent) = match t.kind {
                ToastKind::Success => (IconName::CircleCheck, p.green),
                ToastKind::Info => (IconName::Info, p.accent),
                ToastKind::Error => (IconName::CircleAlert, p.red),
            };
            div()
                .id(SharedString::from(format!("inapp-toast-{}", t.id)))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border_strong)
                .shadow_lg()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(gpui_kit::Rems(12.0 / 16.0))
                .text_color(p.text)
                .child(
                    div()
                        .text_color(accent)
                        .child(Icon::new(icon).size(icon_size_for_font(12.5))),
                )
                .child(t.message.clone())
                .into_any_element()
        })
        .collect();

    Some(
        deferred(
            div()
                .absolute()
                .right(px(16.0))
                .bottom(px(16.0))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(6.0))
                .children(items),
        )
        .with_priority(40)
        .into_any_element(),
    )
}
