use gpui_kit::assets::IconName;
use gpui_kit::{
    div, img, px, App, Entity, FontWeight, IntoElement, ParentElement, Styled,
};

use crate::assets::LatchAssets;
use crate::state::{ActiveModal, AppStore};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, BtnVariant};

pub fn render_empty_state(store: &Entity<AppStore>, cx: &App) -> impl IntoElement {
    let p = *LatchPalette::global(cx);
    let logo_src = LatchAssets::global(cx).brand_icon_source(&store.read(cx).settings.brand_icon);
    let store_add = store.clone();

    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(28.0))
        .child(
            div()
                .w(px(440.0))
                .p(px(28.0))
                .rounded(px(12.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border_strong)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .w(px(52.0))
                        .h(px(52.0))
                        .rounded(px(12.0))
                        .bg(p.surface_2)
                        .border_1()
                        .border_color(p.border)
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(img(logo_src).w(px(38.0)).h(px(38.0))),
                )
                .child(
                    div()
                        .text_size(gpui_kit::Rems(1.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Create your first workspace instance"),
                )
                .child(
                    div()
                        .text_size(gpui_kit::Rems(12.5 / 16.0))
                        .text_color(p.muted)
                        .text_center()
                        .child(
                            "Select a local project folder to launch an isolated MCP server and tunnel URL. Attach multiple folders, auto-load project rules & skills, and track per-conversation rollbacks.",
                        ),
                )
                .child(div().pt(px(4.0)).child(action_btn(
                    "btn-empty-new-instance",
                    "New Instance",
                    Some(IconName::Plus),
                    BtnVariant::Primary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        store_add.update(cx, |s, cx| s.open_modal(ActiveModal::CreateInstance, cx));
                    },
                ))),
        )
}
