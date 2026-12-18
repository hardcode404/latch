use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    deferred, div, prelude::FluentBuilder as _, px, App, ClickEvent, Div, ElementId, FontWeight,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, SharedString, Size,
    StatefulInteractiveElement, Styled, Window,
};

use crate::theme::LatchPalette;
use crate::views::helpers::{dropdown_item, icon_size_for_font};

pub fn modal_card_frame(width: f32, p: LatchPalette) -> Div {
    div()
        .w(px(width))
        .max_w(px(width))
        .max_h(px(760.0))
        .rounded(px(12.0))
        .bg(p.surface)
        .border_1()
        .border_color(p.border_strong)
        .shadow_lg()
        .flex()
        .flex_col()
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_scroll(|_, _, cx| {
            cx.stop_propagation();
        })
}

pub fn modal_card_frame_viewport(preferred_w: f32, viewport: Size<Pixels>, p: LatchPalette) -> Div {
    let vw: f32 = viewport.width.into();
    let vh: f32 = viewport.height.into();
    let w = preferred_w.min((vw - 36.0).max(460.0));
    let max_h = (vh - 32.0).max(480.0);
    div()
        .w(px(w))
        .max_w(px(w))
        .max_h(px(max_h))
        .rounded(px(12.0))
        .bg(p.surface)
        .border_1()
        .border_color(p.border_strong)
        .shadow_lg()
        .flex()
        .flex_col()
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_scroll(|_, _, cx| {
            cx.stop_propagation();
        })
}

pub fn modal_header_bar(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    p: LatchPalette,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(20.0))
        .py(px(14.0))
        .border_b_1()
        .border_color(p.border)
        .flex()
        .items_start()
        .justify_between()
        .gap(px(12.0))
        .flex_shrink_0()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(gpui_kit::Rems(15.0 / 16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(title.into()),
                )
                .when_some(subtitle, |this, sub| {
                    this.child(div().text_size(gpui_kit::Rems(12.0 / 16.0)).text_color(p.muted).child(sub))
                }),
        )
        .child(
            div()
                .id("btn-modal-close-x")
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .cursor_pointer()
                .text_color(p.muted)
                .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
                .on_click(move |ev, win, cx| {
                    cx.stop_propagation();
                    on_close(ev, win, cx);
                })
                .child(Icon::new(IconName::X).size(icon_size_for_font(13.0))),
        )
}

pub fn modal_footer_bar(p: LatchPalette) -> Div {
    div()
        .w_full()
        .px(px(20.0))
        .py(px(12.0))
        .border_t_1()
        .border_color(p.border)
        .bg(p.sidebar_bg)
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .flex_shrink_0()
}

pub fn form_label(text: impl Into<SharedString>, p: LatchPalette) -> Div {
    div()
        .text_size(gpui_kit::Rems(12.0 / 16.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_2)
        .child(text.into())
}

pub fn form_hint(text: impl Into<SharedString>, p: LatchPalette) -> Div {
    div()
        .text_size(gpui_kit::Rems(11.5 / 16.0))
        .text_color(p.muted)
        .child(text.into())
}

pub fn form_checkbox_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    p: LatchPalette,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w_full()
        .flex()
        .items_start()
        .gap(px(8.0))
        .cursor_pointer()
        .text_size(gpui_kit::Rems(12.5 / 16.0))
        .text_color(p.text_2)
        .hover(move |s| s.text_color(p.text))
        .on_click(move |ev, win, cx| {
            cx.stop_propagation();
            on_toggle(ev, win, cx);
        })
        .child(
            div()
                .mt(px(2.0))
                .w(px(15.0))
                .h(px(15.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(if checked { p.accent } else { p.border_strong })
                .bg(if checked { p.accent } else { p.input_bg })
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .text_color(p.accent_fg)
                .when(checked, |c| {
                    c.child(Icon::new(IconName::Check).size(icon_size_for_font(10.0)))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .child(label.into()),
        )
}

#[allow(clippy::too_many_arguments)]
pub fn modal_select_dropdown(
    btn_id: impl Into<ElementId>,
    pop_id: impl Into<ElementId>,
    current_label: impl Into<SharedString>,
    options: Vec<(String, String)>,
    is_open: bool,
    open_upward: bool,
    p: LatchPalette,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_select: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let pop_id_el = pop_id.into();
    let label_str: SharedString = current_label.into();

    div()
        .relative()
        .w_full()
        .child(
            div()
                .id(btn_id)
                .w_full()
                .min_h(px(36.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(p.input_bg)
                .border_1()
                .border_color(if is_open {
                    p.border_strong
                } else {
                    p.border
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .text_size(gpui_kit::Rems(12.5 / 16.0))
                .text_color(p.text)
                .cursor_pointer()
                .hover(move |s| s.border_color(p.border_strong))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(move |ev, win, cx| {
                    cx.stop_propagation();
                    on_toggle(ev, win, cx);
                })
                .child(div().truncate().flex_1().child(label_str))
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(icon_size_for_font(12.0))
                        .text_color(p.muted),
                ),
        )
        .when(is_open && !options.is_empty(), |this| {
            let items: Vec<_> = options
                .into_iter()
                .enumerate()
                .map(|(i, (val, lbl))| {
                    let cb = on_select.clone();
                    dropdown_item(
                        SharedString::from(format!("msel-opt-{i}-{val}")),
                        lbl,
                        None,
                        false,
                        false,
                        p,
                        move |_, win, cx| {
                            cb(val.clone(), win, cx);
                        },
                    )
                })
                .collect();

            // Keep position/inset/chrome on the outer shell so `deferred` preserves floating
            // placement instead of `overflow_y_scrollbar()` wrapping and stripping `absolute`.
            let menu_list = div()
                .id(pop_id_el)
                .w_full()
                .max_h(px(236.0))
                .overflow_y_scroll()
                .p(px(5.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(items);

            let mut menu_shell = div()
                .absolute()
                .left_0()
                .right_0()
                .max_h(px(240.0))
                .rounded(px(9.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border_strong)
                .shadow_lg()
                .overflow_hidden()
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
                .child(menu_list);

            menu_shell = if open_upward {
                menu_shell.bottom(px(40.0))
            } else {
                menu_shell.top(px(40.0))
            };
            this.child(deferred(menu_shell).with_priority(30))
        })
}

pub fn ag_group(p: LatchPalette) -> Div {
    div()
        .w_full()
        .rounded(px(10.0))
        .bg(p.bg)
        .border_1()
        .border_color(p.border)
        .flex()
        .flex_col()
}
