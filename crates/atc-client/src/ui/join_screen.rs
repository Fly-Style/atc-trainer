use gpui::{div, prelude::*, px, rgb, SharedString};

use crate::core::{view_model::JoinScreenProps, workspace::UserIntent};

use super::{
    theme::{error_banner, toolbar_button, BORDER, MUTED, PANEL},
    JoinFormInputs, UiDispatcher, UiEvent,
};

pub(super) fn render_join_screen(
    props: JoinScreenProps,
    inputs: Option<&JoinFormInputs>,
    error: Option<SharedString>,
    dispatch: &UiDispatcher,
) -> gpui::Div {
    let card = div()
        .flex()
        .flex_col()
        .gap_3()
        .w_full()
        .max_w(px(420.0))
        .p_5()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER));
    let card = match props {
        JoinScreenProps::Form { busy } => card
            .child(div().text_lg().child("Join as Student"))
            .when_some(inputs, |card, inputs| {
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Host address")
                        .child(inputs.address.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Student invitation")
                        .child(inputs.invitation.clone()),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        toolbar_button(
                            "submit-join",
                            if busy { "Joining…" } else { "Join Session" },
                        )
                        .when(!busy, |button| {
                            button.on_click(dispatch.callback(UiEvent::SubmitJoin))
                        }),
                    )
                    .when(!busy, |buttons| {
                        buttons.child(
                            toolbar_button("back", "Back")
                                .on_click(dispatch.intent_callback(UserIntent::CloseJoinForm)),
                        )
                    }),
            ),
        JoinScreenProps::SectorMismatch {
            title,
            id,
            description,
            busy,
        } => card
            .child(div().text_lg().child("Select the session sector"))
            .child(div().child(title))
            .child(div().text_color(rgb(MUTED)).child(id))
            .child(div().text_color(rgb(MUTED)).child(description))
            .child(
                div().flex().child(
                    toolbar_button(
                        "open-matching-sector",
                        if busy {
                            "Opening…"
                        } else {
                            "Select Sector…"
                        },
                    )
                    .when(!busy, |button| {
                        button.on_click(dispatch.intent_callback(UserIntent::OpenSectorRequested))
                    }),
                ),
            ),
    };
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p_4()
        .child(card.children(error.map(error_banner)))
}
