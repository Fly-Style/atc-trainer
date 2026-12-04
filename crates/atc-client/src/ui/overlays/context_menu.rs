use crate::core::context_menu::{ContextMenuProps, HEADER_HEIGHT, ROW_HEIGHT};
use crate::ui::{
    theme::{BORDER, MUTED, PANEL, SELECTED},
    UiDispatcher, UiEvent,
};
use gpui::{div, prelude::*, rgb};
pub(crate) fn render_context_menu(
    props: &ContextMenuProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("aircraft-context-menu")
        .absolute()
        .top(props.bounds.origin.y)
        .left(props.bounds.origin.x)
        .w(props.bounds.size.width)
        .max_h(props.bounds.size.height)
        .occlude()
        .overflow_hidden()
        .overflow_y_scroll()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .on_mouse_down_out({
            let dispatch = dispatch.clone();
            move |_, window, cx| dispatch.emit(UiEvent::DismissAircraftMenu, window, cx)
        })
        .child(
            div()
                .flex()
                .items_center()
                .h(HEADER_HEIGHT)
                .flex_shrink_0()
                .px_3()
                .border_b_1()
                .border_color(rgb(BORDER))
                .text_xs()
                .text_color(rgb(MUTED))
                .child(div().truncate().child(props.header.clone())),
        )
        .children(props.rows.iter().flatten().map(|row| {
            div()
                .id(row.label)
                .flex()
                .items_center()
                .h(ROW_HEIGHT)
                .flex_shrink_0()
                .px_3()
                .text_sm()
                .child(div().truncate().child(row.label))
                .when(row.action.is_none(), |row| row.text_color(rgb(MUTED)))
                .when_some(row.action, |row, action| {
                    row.cursor_pointer()
                        .hover(|style| style.bg(rgb(SELECTED)))
                        .on_click(dispatch.callback(UiEvent::ChooseAircraftMenuAction(action)))
                })
        }))
}
