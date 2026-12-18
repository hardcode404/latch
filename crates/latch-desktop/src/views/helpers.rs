use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{
    div, prelude::FluentBuilder as _, px, App, ClickEvent, Div, ElementId, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window,
};

use crate::state::models::{op_letter, ContextMeterLevel, ConvContextStats, DotState};
use crate::theme::LatchPalette;

/// Scale an icon proportionally to the label/button font size using `rem` units so icons
/// stay balanced alongside text at every `ui_scale` setting (85%–130%).
pub fn icon_size_for_font(font_px_at_16: f32) -> gpui_kit::Rems {
    gpui_kit::Rems((font_px_at_16 * 1.08) / 16.0)
}

pub fn dot_color(state: DotState, p: LatchPalette) -> Hsla {
    match state {
        DotState::Online => p.green,
        DotState::Connecting => p.amber,
        DotState::Error => p.red,
        DotState::Offline => p.muted,
    }
}

pub fn status_dot(state: DotState, p: LatchPalette) -> Div {
    div()
        .w(px(7.0))
        .h(px(7.0))
        .rounded(px(999.0))
        .flex_shrink_0()
        .bg(dot_color(state, p))
}

pub fn count_pill(text: impl Into<SharedString>, p: LatchPalette) -> Div {
    div()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(999.0))
        .bg(p.surface_2)
        .text_size(gpui_kit::Rems(11.0 / 16.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_2)
        .child(text.into())
}

pub fn op_pill(op: &str, p: LatchPalette) -> Div {
    let lower = op.to_ascii_lowercase();
    let (bg, border, fg) = match lower.as_str() {
        "create" | "add" | "write" => (p.green_soft, p.green_border, p.green),
        "delete" | "remove" => (p.red_soft, p.red_border, p.red),
        "revert" | "rollback" => (p.accent_soft, p.accent_border, p.accent),
        _ => (p.amber_soft, p.amber_border, p.amber),
    };
    div()
        .min_w(px(20.0))
        .h(px(19.0))
        .px(px(5.0))
        .rounded(px(5.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .text_size(gpui_kit::Rems(10.0 / 16.0))
        .font_weight(FontWeight::BOLD)
        .text_color(fg)
        .child(op_letter(op))
}

pub fn resume_id_chip(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    p: LatchPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(p.accent_soft)
        .border_1()
        .border_color(p.accent_border)
        .text_size(gpui_kit::Rems(11.0 / 16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.accent)
        .cursor_pointer()
        .hover(move |s| s.opacity(0.88))
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(text.into())
}

pub fn resume_id_badge_static(text: impl Into<SharedString>, p: LatchPalette) -> Div {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(p.accent_soft)
        .border_1()
        .border_color(p.accent_border)
        .text_size(gpui_kit::Rems(11.0 / 16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.accent)
        .child(text.into())
}

pub fn pin_badge(label: &'static str, p: LatchPalette) -> Div {
    div()
        .px(px(7.0))
        .py(px(1.5))
        .rounded(px(999.0))
        .bg(p.green_soft)
        .border_1()
        .border_color(p.green_border)
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(gpui_kit::Rems(10.5 / 16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.green)
        .child(Icon::new(IconName::Pin).size(icon_size_for_font(10.5)))
        .child(label)
}

pub fn folder_tag(label: impl Into<SharedString>, p: LatchPalette) -> Div {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(p.surface_2)
        .border_1()
        .border_color(p.border)
        .text_size(gpui_kit::Rems(11.0 / 16.0))
        .text_color(p.text_2)
        .child(label.into())
}

pub fn scope_tag(label: impl Into<SharedString>, highlighted: bool, p: LatchPalette) -> Div {
    let (bg, border, fg) = if highlighted {
        (p.accent_soft, p.accent_border, p.accent)
    } else {
        (p.surface_2, p.border, p.text_2)
    };
    div()
        .px(px(7.0))
        .py(px(1.5))
        .rounded(px(999.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(gpui_kit::Rems(10.5 / 16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(label.into())
}

pub type ClickCallback = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

pub fn context_meter_chip(
    reset_btn_id: impl Into<ElementId>,
    stats: ConvContextStats,
    p: LatchPalette,
    on_reset: Option<ClickCallback>,
) -> Option<gpui_kit::AnyElement> {
    if !stats.is_visible() {
        return None;
    }
    let (bg, border, fg, fill_color) = match stats.level {
        ContextMeterLevel::Normal => (p.surface_2, p.border, p.text_2, p.accent),
        ContextMeterLevel::Warn => (p.amber_soft, p.amber_border, p.amber, p.amber),
        ContextMeterLevel::Urgent => (p.red_soft, p.red_border, p.red, p.red),
    };
    let bar_width = (38.0 * (stats.fill_pct() / 100.0)).round().clamp(0.0, 38.0);
    let label_text = if stats.calls > 0 {
        format!("{} ({} calls)", stats.label(), stats.calls)
    } else {
        stats.label()
    };

    Some(
        div()
            .px(px(7.0))
            .py(px(2.0))
            .rounded(px(999.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(gpui_kit::Rems(10.5 / 16.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .when(stats.budget > 0, |this| {
                this.child(
                    div()
                        .w(px(38.0))
                        .h(px(4.0))
                        .rounded(px(999.0))
                        .bg(p.bg)
                        .overflow_hidden()
                        .flex_shrink_0()
                        .child(
                            div()
                                .w(px(bar_width))
                                .h_full()
                                .rounded(px(999.0))
                                .bg(fill_color),
                        ),
                )
            })
            .child(label_text)
            .when_some(on_reset, |this, reset_cb| {
                this.child(
                    div()
                        .id(reset_btn_id)
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(999.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(p.muted)
                        .hover(move |s| s.bg(p.bg).text_color(p.text))
                        .on_click(move |ev, window, cx| {
                            cx.stop_propagation();
                            reset_cb(ev, window, cx);
                        })
                        .child(Icon::new(IconName::RotateCcw).size(icon_size_for_font(10.5))),
                )
            })
            .into_any_element(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalmTone {
    Default,
    Primary,
    Pinned,
    Copied,
}

pub fn calm_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<IconName>,
    tone: CalmTone,
    p: LatchPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (bg, hover_bg, border, hover_border, fg) = match tone {
        CalmTone::Default => (p.surface_2, p.surface_hover, p.border, p.border_strong, p.text),
        CalmTone::Primary => (p.accent, p.accent_hover, p.accent, p.accent_hover, p.accent_fg),
        CalmTone::Pinned => (p.amber_soft, p.amber_border, p.amber_border, p.amber, p.amber),
        CalmTone::Copied => (p.green_soft, p.green_soft, p.green_border, p.green_border, p.green),
    };

    div()
        .id(id)
        .min_h(px(29.0))
        .px(px(9.0))
        .py(px(3.5))
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(gpui_kit::Rems(11.5 / 16.0))
        .font_weight(if tone == CalmTone::Primary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(fg)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .flex_shrink_0()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .when_some(icon, |this, ic| {
            this.child(Icon::new(ic).size(icon_size_for_font(11.5)))
        })
        .child(label.into())
}

pub fn icon_btn_xs(
    id: impl Into<ElementId>,
    icon: IconName,
    p: LatchPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .text_color(p.muted)
        .hover(move |s| s.bg(p.surface_hover).text_color(p.text))
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .child(Icon::new(icon).size(icon_size_for_font(12.5)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum BtnVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
    DangerOutline,
    SelectActive,
}

#[allow(clippy::too_many_arguments)]
pub fn action_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<IconName>,
    variant: BtnVariant,
    disabled: bool,
    compact: bool,
    p: LatchPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (bg, hover_bg, fg, border) = match variant {
        BtnVariant::Primary => (p.accent, p.accent_hover, p.accent_fg, p.accent),
        BtnVariant::Secondary => (p.surface_2, p.surface_hover, p.text, p.border_strong),
        BtnVariant::Ghost => (
            gpui_kit::rgba(0x00000000).into(),
            p.surface_hover,
            p.text_2,
            gpui_kit::rgba(0x00000000).into(),
        ),
        BtnVariant::Danger => (p.red, p.red, p.accent_fg, p.red),
        BtnVariant::DangerOutline => (p.red_soft, p.red_border, p.red, p.red_border),
        BtnVariant::SelectActive => (p.accent_soft, p.accent_border, p.accent, p.accent_border),
    };

    let h = if compact { 27.0 } else { 31.0 };
    let px_pad = if compact { 9.0 } else { 11.0 };
    let text_sz = if compact { 11.5 } else { 12.5 };

    div()
        .id(id)
        .min_h(px(h))
        .px(px(px_pad))
        .py(px(3.0))
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .text_size(gpui_kit::Rems(text_sz / 16.0))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .flex_shrink_0()
        .when(disabled, |this| this.opacity(0.45))
        .when(!disabled, |this| {
            this.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |ev, window, cx| {
                    cx.stop_propagation();
                    on_click(ev, window, cx);
                })
        })
        .when_some(icon, |this, ic| {
            this.child(Icon::new(ic).size(icon_size_for_font(text_sz)))
        })
        .child(label.into())
}

pub fn dropdown_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<IconName>,
    danger: bool,
    disabled: bool,
    p: LatchPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if danger { p.red } else { p.text };
    let hover_bg = if danger { p.red_soft } else { p.surface_hover };

    div()
        .id(id)
        .w_full()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(gpui_kit::Rems(12.0 / 16.0))
        .text_color(fg)
        .when(disabled, |this| this.opacity(0.45))
        .when(!disabled, |this| {
            this.cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |ev, window, cx| {
                    cx.stop_propagation();
                    on_click(ev, window, cx);
                })
        })
        .when_some(icon, |this, ic| {
            this.child(Icon::new(ic).size(icon_size_for_font(12.0)))
        })
        .child(label.into())
}

pub fn dropdown_sep(p: LatchPalette) -> Div {
    div().w_full().h(px(1.0)).my(px(4.0)).bg(p.border)
}

pub fn field_caption(text: &'static str, p: LatchPalette) -> Div {
    div()
        .text_size(gpui_kit::Rems(10.0 / 16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.muted)
        .child(text)
}
