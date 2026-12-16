use super::{
    theme::{BORDER, MUTED, PANEL, SELECTED, SIDEBAR_ROW_HOVER},
    UiDispatcher,
};
use crate::core::{view_model::SidebarProps, workspace::UserIntent};
use gpui::{div, prelude::*, px, rgb, ScrollHandle};

pub(super) fn render_sidebar(
    props: &SidebarProps<'_>,
    scroll: &ScrollHandle,
    dispatch: &UiDispatcher,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .w(px(132.0))
        .flex_shrink_0()
        .bg(rgb(PANEL))
        .border_r_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(rgb(MUTED))
                .child("AIRPORTS"),
        )
        .child(
            div()
                .id("airports")
                .min_h_0()
                .track_scroll(scroll)
                .overflow_y_scroll()
                .children(props.airports.iter().enumerate().map(|(index, airport)| {
                    div()
                        .id(index)
                        .px_3()
                        .py_1()
                        .text_sm()
                        .cursor_pointer()
                        .when(index == props.selected, |row| row.bg(rgb(SELECTED)))
                        .hover(|row| row.bg(rgb(SIDEBAR_ROW_HOVER)))
                        .child(airport.id.clone())
                        .on_click(dispatch.intent_callback(UserIntent::SelectAirport(index)))
                })),
        )
}
