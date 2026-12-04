use super::theme::{AIRCRAFT_SELECTED, BORDER, MUTED, PANEL};
use crate::core::view_model::StatusBarProps;
use gpui::{div, prelude::*, rgb};

pub(super) fn render_status_bar(props: &StatusBarProps) -> gpui::Div {
    div()
        .px_3()
        .py_1()
        .flex_shrink_0()
        .bg(rgb(PANEL))
        .border_t_1()
        .border_color(rgb(BORDER))
        .text_xs()
        .text_color(rgb(MUTED))
        .child(props.hint)
        .children(
            props
                .prompt
                .map(|prompt| div().text_color(rgb(AIRCRAFT_SELECTED)).child(prompt)),
        )
}
