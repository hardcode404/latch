use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::Icon;
use gpui_kit::{
    div, ease_out_quint, img, prelude::FluentBuilder as _, px, Animation, AnimationExt as _, App,
    ClickEvent, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
};
use serde_json::json;

use crate::assets::LatchAssets;
use crate::bridge::CoreBridge;
use crate::state::models::{folder_label, InstanceView};
use crate::state::{ActiveModal, AppStore, OpenPopup, ToastKind};
use crate::theme::LatchPalette;
use crate::views::helpers::{count_pill, icon_size_for_font, status_dot};

fn footer_nav_item(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    active: bool,
    badge: Option<String>,
    p: LatchPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w_full()
        .min_h(px(36.0))
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .border_1()
        .border_color(if active {
            p.selected_border
        } else {
            gpui_kit::rgba(0x00000000).into()
        })
        .when(active, |this| this.bg(p.selected_bg))
        .hover(move |s| {
            s.bg(if active { p.selected_bg } else { p.surface_hover })
                .text_color(p.text)
        })
        .text_size(gpui_kit::Rems(12.5 / 16.0))
        .font_weight(if active {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active { p.text } else { p.text_2 })
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .child(Icon::new(icon).size(icon_size_for_font(12.5)))
                .child(label),
        )
        .when_some(badge, |this, b| this.child(count_pill(b, p)))
}

fn render_instance_card(
    inst: &InstanceView,
    store: &Entity<AppStore>,
    is_selected: bool,
    folder_filter: &str,
    open_popup: &Option<OpenPopup>,
    p: LatchPalette,
) -> impl IntoElement {
    let inst_id = inst.id.clone();
    let inst_name = inst.name.clone();
    let inst_running = inst.is_running();
    let dot = inst.dot_state();
    let sorted = inst.sorted_folders();
    let total_convs = inst.count_conversations_for_folder("");
    let show_disabled_divider = !sorted.active.is_empty() && !sorted.disabled.is_empty();
    let menu_open = matches!(
        open_popup,
        Some(OpenPopup::InstanceMenu { inst_id: open_id, .. }) if open_id == &inst.id
    );

    let store_sel = store.clone();
    let id_sel = inst_id.clone();

    let store_inst_r = store.clone();
    let id_inst_r = inst_id.clone();

    let store_more = store.clone();
    let id_more = inst_id.clone();

    let mut folder_rows: Vec<gpui_kit::AnyElement> = Vec::new();
    if is_selected {
        // "All Folders" filter row
        let all_active = folder_filter.eq_ignore_ascii_case("all");
        let store_all = store.clone();
        folder_rows.push(
            div()
                .id(SharedString::from(format!("tree-all-{}", inst.id)))
                .w_full()
                .min_h(px(32.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(if all_active {
                    p.selected_border
                } else {
                    gpui_kit::rgba(0x00000000).into()
                })
                .when(all_active, |this| this.bg(p.selected_bg))
                .hover(move |s| {
                    s.bg(if all_active {
                        p.selected_bg
                    } else {
                        p.surface_hover
                    })
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .text_size(gpui_kit::Rems(12.0 / 16.0))
                .text_color(if all_active { p.text } else { p.text_2 })
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    store_all.update(cx, |s, cx| s.select_folder_filter("all".to_string(), cx));
                    CoreBridge::global(cx).clone().refresh_intel_for_current(cx);
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .child(Icon::new(IconName::Layers).size(icon_size_for_font(12.0)))
                        .child("All Folders"),
                )
                .child(
                    div()
                        .text_size(gpui_kit::Rems(11.0 / 16.0))
                        .text_color(p.muted)
                        .child(total_convs.to_string()),
                )
                .into_any_element(),
        );

        let mut rendered_divider = false;
        for (idx, folder) in sorted.ordered.iter().enumerate() {
            let is_disabled = sorted.disabled_set.contains(&folder.to_lowercase());
            let is_inactive = is_disabled || !inst_running;
            let is_primary = inst.project_dir.eq_ignore_ascii_case(folder);
            if show_disabled_divider && is_disabled && !rendered_divider {
                rendered_divider = true;
                folder_rows.push(
                    div()
                        .pt(px(6.0))
                        .pb(px(2.0))
                        .px(px(6.0))
                        .text_size(gpui_kit::Rems(10.0 / 16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.muted)
                        .child(format!("Disabled ({})", sorted.disabled.len()))
                        .into_any_element(),
                );
            }

            let is_filtered = folder_filter.eq_ignore_ascii_case(folder);
            let f_count = inst.count_conversations_for_folder(folder);
            let label = folder_label(folder);

            let store_pick = store.clone();
            let folder_pick = folder.clone();

            let folder_open = folder.clone();

            let store_ctx = store.clone();
            let id_ctx = inst.id.clone();
            let folder_ctx = folder.clone();

            let store_ctx_r = store.clone();
            let id_ctx_r = inst.id.clone();
            let folder_ctx_r = folder.clone();

            folder_rows.push(
                div()
                    .id(SharedString::from(format!("tree-f-{}-{idx}", inst.id)))
                    .w_full()
                    .min_h(px(32.0))
                    .pl(px(8.0))
                    .pr(px(4.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(if is_filtered {
                        p.selected_border
                    } else {
                        gpui_kit::rgba(0x00000000).into()
                    })
                    .when(is_filtered, |this| this.bg(p.selected_bg))
                    .when(is_inactive, |this| this.opacity(0.58))
                    .hover(move |s| {
                        s.bg(if is_filtered {
                            p.selected_bg
                        } else {
                            p.surface_hover
                        })
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let x: f32 = ev.position.x.into();
                        let y: f32 = ev.position.y.into();
                        store_ctx_r.update(cx, |s, cx| {
                            s.open_popup = Some(OpenPopup::FolderContext {
                                inst_id: id_ctx_r.clone(),
                                folder: folder_ctx_r.clone(),
                                x,
                                y,
                            });
                            cx.notify();
                        });
                    })
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        store_pick.update(cx, |s, cx| {
                            s.select_folder_filter(folder_pick.clone(), cx);
                        });
                        CoreBridge::global(cx).clone().refresh_intel_for_current(cx);
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded(px(999.0))
                                    .flex_shrink_0()
                                    .when(is_inactive, |this| {
                                        this.border_1().border_color(p.muted)
                                    })
                                    .when(!is_inactive && is_primary, |this| this.bg(p.green))
                                    .when(!is_inactive && !is_primary, |this| this.bg(p.accent)),
                            )
                            .child(Icon::new(IconName::Folder).size(icon_size_for_font(12.0)))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(gpui_kit::Rems(12.0 / 16.0))
                                    .text_color(if is_filtered { p.text } else { p.text_2 })
                                    .child(label),
                            )
                            .when(is_disabled, |this| {
                                this.child(
                                    div()
                                        .px(px(4.0))
                                        .rounded(px(4.0))
                                        .bg(p.surface_2)
                                        .text_size(gpui_kit::Rems(9.5 / 16.0))
                                        .text_color(p.muted)
                                        .child("Off"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .text_size(gpui_kit::Rems(11.0 / 16.0))
                                    .text_color(p.muted)
                                    .pr(px(2.0))
                                    .child(f_count.to_string()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("tree-open-{}-{idx}", inst.id)))
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(p.muted)
                                    .hover(move |s| s.bg(p.surface_2).text_color(p.text))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        CoreBridge::global(cx).clone().invoke(
                                            "latch:open-folder",
                                            vec![json!(folder_open)],
                                            cx,
                                            |_, _| {},
                                        );
                                    })
                                    .child(
                                        Icon::new(IconName::ExternalLink)
                                            .size(icon_size_for_font(10.5)),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("tree-fmore-{}-{idx}", inst.id)))
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(p.muted)
                                    .hover(move |s| s.bg(p.surface_2).text_color(p.text))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        move |ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            let x: f32 = ev.position.x.into();
                                            let y: f32 = ev.position.y.into();
                                            store_ctx.update(cx, |s, cx| {
                                                s.open_popup = Some(OpenPopup::FolderContext {
                                                    inst_id: id_ctx.clone(),
                                                    folder: folder_ctx.clone(),
                                                    x,
                                                    y: y + 12.0,
                                                });
                                                cx.notify();
                                            });
                                        },
                                    )
                                    .child(Icon::new(IconName::Ellipsis).size(icon_size_for_font(11.0))),
                            ),
                    )
                    .into_any_element(),
            );
        }

        // "+ Attach Folder" row
        let id_attach = inst.id.clone();
        folder_rows.push(
            div()
                .id(SharedString::from(format!("tree-attach-{}", inst.id)))
                .w_full()
                .min_h(px(30.0))
                .px(px(8.0))
                .py(px(3.0))
                .mt(px(2.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(gpui_kit::Rems(11.5 / 16.0))
                .text_color(p.muted)
                .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    CoreBridge::global(cx)
                        .clone()
                        .pick_and_attach_folder(id_attach.clone(), cx);
                })
                .child(Icon::new(IconName::Plus).size(icon_size_for_font(11.5)))
                .child("Attach Folder")
                .into_any_element(),
        );
    }

    div()
        .relative()
        .w_full()
        .rounded(px(8.0))
        .border_1()
        .border_color(if is_selected {
            p.border_strong
        } else {
            gpui_kit::rgba(0x00000000).into()
        })
        .bg(if is_selected {
            p.surface
        } else {
            gpui_kit::rgba(0x00000000).into()
        })
        .p(px(4.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .id(SharedString::from(format!("tree-inst-{}", inst.id)))
                .w_full()
                .min_h(px(34.0))
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(p.surface_hover))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let x: f32 = ev.position.x.into();
                    let y: f32 = ev.position.y.into();
                    store_inst_r.update(cx, |s, cx| {
                        s.open_popup = Some(OpenPopup::InstanceMenu {
                            inst_id: id_inst_r.clone(),
                            x,
                            y,
                        });
                        cx.notify();
                    });
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    store_sel.update(cx, |s, cx| s.select_instance(id_sel.clone(), cx));
                    CoreBridge::global(cx).clone().refresh_intel_for_current(cx);
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .child(status_dot(dot, p))
                        .child(
                            div()
                                .truncate()
                                .text_size(gpui_kit::Rems(12.5 / 16.0))
                                .font_weight(if is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(p.text)
                                .child(inst_name),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                .text_color(p.muted)
                                .child(format!(":{}", inst.port)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("tree-more-{}", inst.id)))
                                .w(px(24.0))
                                .h(px(24.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(menu_open, |this| this.bg(p.surface_2).text_color(p.text))
                                .when(!menu_open, |this| this.text_color(p.muted))
                                .hover(move |s| s.bg(p.surface_2).text_color(p.text))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        let x: f32 = ev.position.x.into();
                                        let y: f32 = ev.position.y.into();
                                        store_more.update(cx, |s, cx| {
                                            let same = matches!(
                                                &s.open_popup,
                                                Some(OpenPopup::InstanceMenu { inst_id, .. })
                                                    if inst_id == &id_more
                                            );
                                            s.open_popup = if same {
                                                None
                                            } else {
                                                Some(OpenPopup::InstanceMenu {
                                                    inst_id: id_more.clone(),
                                                    x,
                                                    y: y + 12.0,
                                                })
                                            };
                                            cx.notify();
                                        });
                                    },
                                )
                                .child(
                                    Icon::new(IconName::Ellipsis).size(icon_size_for_font(12.0)),
                                ),
                        ),
                ),
        )
        .when(is_selected, |this| {
            this.child(
                div()
                    .w_full()
                    .pl(px(4.0))
                    .pt(px(2.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(folder_rows)
                    .with_animation(
                        SharedString::from(format!("tree-folders-anim-{}", inst.id)),
                        Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                        |el, delta| el.opacity(delta).max_h(px(520.0 * delta)),
                    ),
            )
        })
}

pub fn render_sidebar(store: &Entity<AppStore>, cx: &App) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let left_width = snap.layout.left_width;
    let brand = snap.brand_title().to_string();
    let logo_src = LatchAssets::global(cx).brand_icon_source(&snap.settings.brand_icon);
    let inst_count = snap.instances.len();
    let arch_count = snap.archived.len();
    let show_archive = snap.show_archive_view;
    let selected_id = snap.selected_instance_id.clone();
    let folder_filter = snap.folder_filter.clone();
    let open_popup = snap.open_popup.clone();
    let global_status = snap.global_status.clone();

    let cards: Vec<gpui_kit::AnyElement> = snap
        .instances
        .iter()
        .map(|inst| {
            let is_sel = !show_archive && selected_id.as_deref() == Some(inst.id.as_str());
            render_instance_card(inst, store, is_sel, &folder_filter, &open_popup, p)
                .into_any_element()
        })
        .collect();

    let store_new = store.clone();
    let store_arch = store.clone();
    let store_ext = store.clone();
    let store_set = store.clone();

    div()
        .w(px(left_width))
        .h_full()
        .flex_shrink_0()
        .bg(p.sidebar_bg)
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            // Top Brand + New Instance CTA
            div()
                .p(px(12.0))
                .pb(px(8.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(2.0))
                        .child(
                            div()
                                .w(px(30.0))
                                .h(px(30.0))
                                .rounded(px(8.0))
                                .bg(p.surface)
                                .border_1()
                                .border_color(p.border)
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .child(img(logo_src).w(px(24.0)).h(px(24.0))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(gpui_kit::Rems(13.5 / 16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(brand),
                                )
                                .child(
                                    div()
                                        .text_size(gpui_kit::Rems(11.0 / 16.0))
                                        .text_color(p.muted)
                                        .child("MCP Workspace Manager"),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("btn-sidebar-new-instance")
                        .w_full()
                        .min_h(px(36.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(p.accent)
                        .hover(move |s| s.bg(p.accent_hover))
                        .cursor_pointer()
                        .text_color(p.accent_fg)
                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                        .font_weight(FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            store_new
                                .update(cx, |s, cx| s.open_modal(ActiveModal::CreateInstance, cx));
                        })
                        .child(Icon::new(IconName::Plus).size(icon_size_for_font(12.5)))
                        .child("New Instance"),
                ),
        )
        .child(
            // Scrollable Instances & Folders Tree
            div()
                .id("sidebar-instances-scroll")
                .flex_1()
                .min_h_0()
                .px(px(10.0))
                .py(px(6.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .overflow_y_scrollbar()
                .child(
                    div()
                        .px(px(4.0))
                        .pb(px(2.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(gpui_kit::Rems(10.5 / 16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.muted)
                                .child("INSTANCES"),
                        )
                        .child(count_pill(inst_count.to_string(), p)),
                )
                .children(cards),
        )
        .when(!global_status.is_empty(), |this| {
            this.child(
                div()
                    .mx(px(10.0))
                    .mb(px(6.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .text_size(gpui_kit::Rems(11.0 / 16.0))
                    .text_color(p.text_2)
                    .child(global_status),
            )
        })
        .child(
            // Bottom Pinned Nav
            div()
                .p(px(10.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(footer_nav_item(
                    "nav-archive",
                    "Archived Chats",
                    IconName::Archive,
                    show_archive,
                    Some(arch_count.to_string()),
                    p,
                    move |_, _, cx| {
                        let opening = store_arch.update(cx, |s, cx| {
                            s.show_archive_view = !s.show_archive_view;
                            s.open_popup = None;
                            cx.notify();
                            s.show_archive_view
                        });
                        if opening {
                            CoreBridge::global(cx).clone().refresh_archived_list(cx);
                        }
                    },
                ))
                .child(footer_nav_item(
                    "nav-ext-mcps",
                    "External MCPs & LLMs",
                    IconName::Link,
                    false,
                    None,
                    p,
                    move |_, _, cx| {
                        store_ext.update(cx, |s, cx| s.open_modal(ActiveModal::ExternalMcps, cx));
                    },
                ))
                .child(footer_nav_item(
                    "nav-settings",
                    "Settings",
                    IconName::Settings,
                    false,
                    None,
                    p,
                    move |_, _, cx| {
                        store_set.update(cx, |s, cx| {
                            s.open_modal(
                                ActiveModal::Settings {
                                    tab: "branding".to_string(),
                                },
                                cx,
                            );
                        });
                    },
                )),
        )
}

#[allow(dead_code)]
fn _keep_toast_kind(_: ToastKind) {}
