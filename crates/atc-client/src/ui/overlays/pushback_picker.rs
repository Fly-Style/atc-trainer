use crate::core::{
    instructor::pushback::{
        PushbackPopoverProps, HEADING_GAP, HEADING_HEADER, HEADING_HEIGHT, HEADING_PADDING,
        HEADING_WIDTH,
    },
    workspace::{PushbackIntent, UserIntent},
};
use crate::ui::{
    theme::{ANCHOR_HOVERED, BORDER, MUTED, PANEL, SELECTED},
    UiDispatcher, UiEvent,
};
use gpui::{div, prelude::*, rgb};
pub(crate) fn render_pushback_picker(
    props: &PushbackPopoverProps<'_>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("pushback-heading-picker")
        .absolute()
        .top(props.bounds.origin.y)
        .left(props.bounds.origin.x)
        .w(props.bounds.size.width)
        .h(props.bounds.size.height)
        .flex()
        .flex_col()
        .occlude()
        .overflow_hidden()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .on_mouse_down_out({
            let dispatch = dispatch.clone();
            move |event, window, cx| {
                dispatch.emit(
                    UiEvent::PushbackPopoverOutsideClick {
                        position: event.position,
                        button: event.button,
                    },
                    window,
                    cx,
                );
            }
        })
        .child(
            div()
                .h(HEADING_HEADER)
                .flex_shrink_0()
                .flex()
                .items_center()
                .px(HEADING_PADDING)
                .border_b_1()
                .border_color(rgb(BORDER))
                .text_xs()
                .text_color(rgb(MUTED))
                .child(div().truncate().child(props.header.clone())),
        )
        .child(
            div()
                .id("pushback-heading-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .p(HEADING_PADDING)
                        .gap(HEADING_GAP)
                        .children(props.headings.iter().map(|(heading, label)| {
                            let heading = *heading;
                            div()
                                .id(usize::from(heading))
                                .w(HEADING_WIDTH)
                                .h(HEADING_HEIGHT)
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(BORDER))
                                .text_color(rgb(ANCHOR_HOVERED))
                                .text_sm()
                                .cursor_pointer()
                                .hover(|style| style.bg(rgb(SELECTED)))
                                .child(label.clone())
                                .on_click(dispatch.intent_callback(UserIntent::Pushback(
                                    PushbackIntent::ChooseHeading {
                                        target_index: props.target_index,
                                        heading,
                                    },
                                )))
                        })),
                ),
        )
}
