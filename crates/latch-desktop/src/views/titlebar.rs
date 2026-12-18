use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, TitleBar};
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, App, ClickEvent, Entity, InteractiveElement, IntoElement,
    MouseButton, ParentElement, StatefulInteractiveElement, Styled, Window,
};
use serde_json::json;

use crate::bridge::CoreBridge;
use crate::state::AppStore;
use crate::theme::{apply_latch_theme, apply_ui_scale, LatchPalette};
use crate::views::helpers::icon_size_for_font;

pub const TITLEBAR_HEIGHT_PX: f32 = 38.0;

fn titlebar_icon_btn(
    id: &'static str,
    icon: IconName,
    active: bool,
    p: LatchPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(30.0))
        .h(px(30.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(if active { p.text_2 } else { p.muted })
        .when(active, |this| this.bg(p.selected_bg))
        .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(Icon::new(icon).size(icon_size_for_font(13.5)))
}

/// Render Latch's 38px Codex-style frameless titlebar:
/// - Left: Left sidebar toggle (`Ctrl+B`)
/// - Center: Drag region (handled by `gpui-component`'s `TitleBar`)
/// - Right: Right preview toggle (`Ctrl+\`), Day/Night theme toggle, divider, native min/max/close
pub fn render_titlebar(
    store: &Entity<AppStore>,
    on_close_override: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let snap = store.read(cx);
    let left_open = snap.layout.left_open;
    let right_open = snap.layout.right_open;
    let is_dark = p.is_dark;

    let store_left = store.clone();
    let store_right = store.clone();
    let store_theme = store.clone();

    TitleBar::new()
        .h(px(TITLEBAR_HEIGHT_PX))
        .bg(p.titlebar_bg)
        .border_b_1()
        .border_color(p.border)
        .pl(px(8.0))
        .pr(px(0.0))
        .on_close_window(on_close_override)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .h_full()
                .pr(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(titlebar_icon_btn(
                            "tb-toggle-left",
                            IconName::PanelLeft,
                            left_open,
                            p,
                            move |_, _, cx| {
                                store_left.update(cx, |s, cx| s.toggle_left_sidebar(cx));
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(titlebar_icon_btn(
                            "tb-toggle-right",
                            IconName::PanelRight,
                            right_open,
                            p,
                            move |_, _, cx| {
                                store_right.update(cx, |s, cx| s.toggle_right_sidebar(cx));
                            },
                        ))
                        .child(titlebar_icon_btn(
                            "tb-toggle-theme",
                            if is_dark { IconName::Sun } else { IconName::Moon },
                            false,
                            p,
                            move |_, window, cx| {
                                let next_theme = if is_dark { "light" } else { "dark" };
                                let next_is_dark = apply_latch_theme(next_theme, Some(window), cx);
                                let cur_scale = store_theme.read(cx).settings.ui_scale;
                                apply_ui_scale(cur_scale, window, cx);
                                store_theme.update(cx, |s, cx| {
                                    s.settings.theme = next_theme.to_string();
                                    s.resolved_is_dark = next_is_dark;
                                    cx.notify();
                                });
                                let bridge = CoreBridge::global(cx).clone();
                                bridge.invoke(
                                    "latch:update-settings",
                                    vec![json!({
                                        "patch": { "theme": next_theme },
                                        "applyModeToExisting": false
                                    })],
                                    cx,
                                    |_, _| {},
                                );
                            },
                        ))
                        .child(div().w(px(1.0)).h(px(16.0)).mx(px(4.0)).bg(p.border_strong)),
                ),
        )
}
