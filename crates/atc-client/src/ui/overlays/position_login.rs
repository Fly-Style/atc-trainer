use gpui::{div, prelude::*, px, rgb, FontWeight, SharedString};

use crate::{
    core::{student::login::{PositionLoginOption, PositionLoginProps}, workspace::UserIntent},
    ui::{
        theme::{
            error_banner, AIRCRAFT_SELECTED, BORDER, BUTTON_BG, BUTTON_DISABLED, BUTTON_HOVER,
            LIST_ROW_HOVER, MUTED, PANEL, SELECTED, TEXT,
        },
        UiDispatcher,
    },
};

pub(crate) fn render_position_login(
    props: PositionLoginProps,
    error: Option<SharedString>,
    dispatch: &UiDispatcher,
) -> gpui::Div {
    let has_airport = props.options.iter().any(|opt| opt.is_airport);
    let has_other = props.options.iter().any(|opt| !opt.is_airport);
    let submitting = props.submitting;

    let mut list = div()
        .id("position-login-list")
        .flex()
        .flex_col()
        .gap_1()
        .max_h(px(300.0))
        .overflow_y_scroll()
        .border_1()
        .border_color(rgb(BORDER))
        .p_1();

    let mut rendered_other_header = false;
    for (index, option) in props.options.iter().enumerate() {
        if has_airport && index == 0 {
            list = list.child(section_label("AIRPORT POSITIONS"));
        }
        if has_airport && has_other && !option.is_airport && !rendered_other_header {
            rendered_other_header = true;
            list = list.child(section_label("OTHER SECTOR POSITIONS"));
        }
        list = list.child(render_option_row(index, option, submitting, dispatch));
    }

    let confirm_button = div()
        .id("confirm-position-login")
        .flex_shrink_0()
        .px_3()
        .py_2()
        .rounded_sm()
        .border_1()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .when(props.confirm_enabled, |button| {
            button
                .bg(rgb(SELECTED))
                .border_color(rgb(AIRCRAFT_SELECTED))
                .text_color(rgb(AIRCRAFT_SELECTED))
                .hover(|style| style.bg(rgb(BUTTON_HOVER)))
                .cursor_pointer()
                .on_click(dispatch.intent_callback(UserIntent::ConfirmPositionLogin))
        })
        .when(!props.confirm_enabled, |button| {
            button
                .bg(rgb(BUTTON_DISABLED))
                .border_color(rgb(BORDER))
                .text_color(rgb(MUTED))
        })
        .child(props.confirm_label);

    let card = div()
        .flex()
        .flex_col()
        .gap_3()
        .w_full()
        .max_w(px(440.0))
        .p_5()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(props.title),
        )
        .child(div().text_sm().text_color(rgb(MUTED)).child(props.subtitle))
        .child(list)
        .child(div().flex().justify_end().child(confirm_button))
        .children(error.map(error_banner));

    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p_4()
        .child(card)
}

fn section_label(label: &'static str) -> impl IntoElement {
    div()
        .px_2()
        .pt_1()
        .pb(px(2.0))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child(label)
}

fn render_option_row(
    index: usize,
    option: &PositionLoginOption,
    submitting: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let callsign = option.callsign.clone();
    let selected = option.selected;
    div()
        .id(("position-login-option", index))
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_sm()
        .border_1()
        .when(selected, |row| {
            row.bg(rgb(SELECTED))
                .border_color(rgb(AIRCRAFT_SELECTED))
                .text_color(rgb(AIRCRAFT_SELECTED))
        })
        .when(!selected, |row| {
            row.bg(rgb(BUTTON_BG))
                .border_color(rgb(BORDER))
                .text_color(rgb(TEXT))
                .when(!submitting, |row| {
                    row.hover(|style| style.bg(rgb(LIST_ROW_HOVER)))
                })
        })
        .when(!submitting, |row| {
            row.cursor_pointer()
                .on_click(dispatch.intent_callback(UserIntent::SelectLoginPosition(callsign)))
        })
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(option.callsign.as_str().to_owned()),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(if selected { AIRCRAFT_SELECTED } else { MUTED }))
                .child(option.frequency_mhz.clone()),
        )
}
