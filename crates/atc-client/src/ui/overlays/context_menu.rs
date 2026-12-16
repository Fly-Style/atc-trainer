use crate::core::{
    instructor::menu::ContextMenuProps,
    menu::{MenuRow, HEADER_HEIGHT, ROW_HEIGHT},
    student::menu::StudentMenuProps,
    view_model::AircraftMenuProps,
    workspace::UserIntent,
};
use crate::ui::{
    text_input::TextInput,
    theme::{BORDER, LIST_ROW_HOVER, MUTED, SELECTED},
    widgets::{overlay_shell, tone_text_color},
    UiDispatcher, UiEvent,
};
use gpui::{div, prelude::*, px, rgb, Bounds, Entity, Pixels, SharedString};

use super::traffic_lists::render_cell_editor_body;

pub(crate) fn render_context_menu(
    props: &AircraftMenuProps,
    cell_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    match props {
        AircraftMenuProps::Instructor(instructor) => render_instructor_menu(instructor, dispatch),
        AircraftMenuProps::Student(student) => render_student_menu(student, cell_input, dispatch),
    }
}

fn menu_shell(
    bounds: Bounds<Pixels>,
    header: SharedString,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    overlay_shell("aircraft-context-menu", bounds.size.width)
        .absolute()
        .top(bounds.origin.y)
        .left(bounds.origin.x)
        .max_h(bounds.size.height)
        .overflow_hidden()
        .overflow_y_scroll()
        .on_mouse_down_out({
            let dispatch = dispatch.clone();
            move |_, window, cx| {
                dispatch.emit_intent(UserIntent::DismissAircraftMenu, window, cx)
            }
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
                .child(div().truncate().child(header)),
        )
}

fn render_menu_row<A: Clone>(
    id: (&'static str, usize),
    row: &MenuRow<A>,
    to_event: impl FnOnce(A) -> UiEvent,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .h(ROW_HEIGHT)
        .flex_shrink_0()
        .when(row.section_break, |el| {
            el.border_t_1().border_color(rgb(BORDER))
        })
        .when(row.indented, |el| {
            el.pl(px(20.0)).pr_3().bg(rgb(LIST_ROW_HOVER))
        })
        .when(!row.indented, |el| el.px_3())
        .text_sm()
        .text_color(rgb(tone_text_color(row.tone)))
        .child(div().truncate().child(row.label.clone()))
        .when_some(row.detail.as_ref(), |el, detail| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(detail.clone()),
            )
        })
        .when_some(row.action.clone(), |el, action| {
            el.cursor_pointer()
                .hover(|style| style.bg(rgb(SELECTED)))
                .on_click(dispatch.callback(to_event(action)))
        })
}

fn render_instructor_menu(
    props: &ContextMenuProps,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    menu_shell(props.bounds, props.header.clone(), dispatch).children(
        props.rows.iter().enumerate().map(|(index, row)| {
            render_menu_row(
                ("instructor-menu-row", index),
                row,
                UiEvent::ChooseAircraftMenuAction,
                dispatch,
            )
        }),
    )
}

fn render_student_menu(
    props: &StudentMenuProps,
    cell_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    menu_shell(props.bounds, props.header.clone(), dispatch).children(
        props.rows.iter().enumerate().map(|(index, row)| {
            let expanded = props
                .active_editor
                .as_ref()
                .filter(|editor| editor.row_index == index);
            let row_el = render_menu_row(
                ("student-menu-row", index),
                row,
                |action| UiEvent::Intent(UserIntent::ChooseStudentMenuAction(action)),
                dispatch,
            );
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .child(row_el)
                .when_some(expanded, |container, editor| {
                    container.child(
                        div()
                            .flex()
                            .flex_col()
                            .border_t_1()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(LIST_ROW_HOVER))
                            .child(render_cell_editor_body(&editor.body, cell_input, dispatch)),
                    )
                })
        }),
    )
}
