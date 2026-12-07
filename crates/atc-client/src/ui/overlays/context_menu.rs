use crate::core::{
    context_menu::{ContextMenuProps, InstructorMenuRowTone, HEADER_HEIGHT, ROW_HEIGHT},
    student_menu::{StudentMenuProps, StudentMenuRowTone},
    view_model::AircraftMenuProps,
};
use crate::ui::{
    theme::{
        AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, LIST_ROW_HOVER, MUTED, PANEL, ROUTE_AMBER,
        SELECTED, TEXT,
    },
    UiDispatcher, UiEvent,
};
use gpui::{div, prelude::*, px, rgb, Bounds, Pixels, SharedString};

pub(crate) fn render_context_menu(
    props: &AircraftMenuProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    match props {
        AircraftMenuProps::Instructor(instructor) => render_instructor_menu(instructor, dispatch),
        AircraftMenuProps::Student(student) => render_student_menu(student, dispatch),
    }
}

fn menu_shell(
    bounds: Bounds<Pixels>,
    header: SharedString,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("aircraft-context-menu")
        .absolute()
        .top(bounds.origin.y)
        .left(bounds.origin.x)
        .w(bounds.size.width)
        .max_h(bounds.size.height)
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
                .child(div().truncate().child(header)),
        )
}

fn render_instructor_menu(
    props: &ContextMenuProps,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    menu_shell(props.bounds, props.header.clone(), dispatch).children(
        props.rows.iter().enumerate().map(|(index, row)| {
            let color = match row.tone {
                InstructorMenuRowTone::Normal => TEXT,
                InstructorMenuRowTone::AccentGreen => AIRCRAFT_SELECTED,
                InstructorMenuRowTone::AccentAmber => ROUTE_AMBER,
                InstructorMenuRowTone::AccentCyan => ANCHOR_MAIN,
                InstructorMenuRowTone::Muted => MUTED,
            };
            div()
                .id(("instructor-menu-row", index))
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
                .text_color(rgb(color))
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
                        .on_click(dispatch.callback(UiEvent::ChooseAircraftMenuAction(action)))
                })
        }),
    )
}

fn render_student_menu(
    props: &StudentMenuProps,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    menu_shell(props.bounds, props.header.clone(), dispatch).children(
        props.rows.iter().enumerate().map(|(index, row)| {
            let color = match row.tone {
                StudentMenuRowTone::Normal => TEXT,
                StudentMenuRowTone::AccentGreen => AIRCRAFT_SELECTED,
                StudentMenuRowTone::AccentAmber => ROUTE_AMBER,
                StudentMenuRowTone::AccentCyan => ANCHOR_MAIN,
                StudentMenuRowTone::Muted => MUTED,
            };
            div()
                .id(("student-menu-row", index))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .h(ROW_HEIGHT)
                .flex_shrink_0()
                .when(row.indented, |el| {
                    el.pl(px(20.0)).pr_3().bg(rgb(LIST_ROW_HOVER))
                })
                .when(!row.indented, |el| el.px_3())
                .text_sm()
                .text_color(rgb(color))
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
                        .on_click(dispatch.callback(UiEvent::ChooseStudentMenuAction(action)))
                })
        }),
    )
}
