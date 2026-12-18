use gpui_kit::{div, px, Entity, IntoElement, ParentElement, Styled};

use crate::bridge::CoreBridge;
use crate::modals::ui::{modal_card_frame, modal_footer_bar, modal_header_bar};
use crate::state::{AppStore, ConfirmAction};
use crate::theme::LatchPalette;
use crate::views::helpers::{action_btn, BtnVariant};

pub fn render_confirm_modal(
    store: &Entity<AppStore>,
    title: String,
    message: String,
    confirm_label: String,
    action: ConfirmAction,
    p: LatchPalette,
) -> impl IntoElement {
    let st_close = store.clone();
    let st_cancel = store.clone();
    let st_ok = store.clone();

    modal_card_frame(440.0, p)
        .child(modal_header_bar(title, None, p, move |_, _, cx| {
            st_close.update(cx, |s, cx| {
                s.close_modal(cx);
            });
        }))
        .child(
            div()
                .px(px(20.0))
                .py(px(16.0))
                .text_size(gpui_kit::Rems(13.0 / 16.0))
                .text_color(p.text_2)
                .child(message),
        )
        .child(
            modal_footer_bar(p)
                .child(action_btn(
                    "btn-confirm-cancel",
                    "Cancel",
                    None,
                    BtnVariant::Secondary,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        st_cancel.update(cx, |s, cx| {
                            s.close_modal(cx);
                        });
                    },
                ))
                .child(action_btn(
                    "btn-confirm-ok",
                    confirm_label,
                    None,
                    BtnVariant::Danger,
                    false,
                    false,
                    p,
                    move |_, _, cx| {
                        st_ok.update(cx, |s, cx| {
                            s.close_modal(cx);
                        });
                        CoreBridge::global(cx)
                            .clone()
                            .execute_confirm_action(action.clone(), cx);
                    },
                )),
        )
}
