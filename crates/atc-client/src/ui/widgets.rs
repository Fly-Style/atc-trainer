//! Shared GPUI rendering primitives for overlays, buttons, chips, badges, and sections.

use gpui::{
    div, prelude::*, px, rgb, App, ClickEvent, Div, ElementId, FontWeight, MouseButton, Pixels,
    SharedString, Stateful, Window,
};

use crate::core::UiTone;

use super::theme::{
    ACTIVE_HOVER_BG, AIRCRAFT_SELECTED, ANCHOR_HOVERED, ANCHOR_MAIN, BORDER, BUTTON_BG,
    BUTTON_DISABLED_BG, BUTTON_DISABLED_BORDER, BUTTON_DISABLED_TEXT, BUTTON_HOVER, DANGER_BG,
    DANGER_HOVER_BG, INFO_BG, INFO_HOVER_BG, MUTED, PANEL, PILL_MUTED_BG, SELECTED,
    SID_MISMATCH_CORAL, TEXT, VECTOR_ORANGE, VECTOR_ORANGE_BG, VECTOR_ORANGE_HOVER_BG, WARNING_BG,
    WARNING_HOVER_BG,
};

/// Resolved RGB colors for a single interactive or badge tone.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ToneStyle {
    pub bg: u32,
    pub border: u32,
    pub text: u32,
    pub hover_bg: u32,
}

/// Single colour lookup table for buttons, chips, and badges across all overlays.
#[must_use]
pub(crate) const fn tone_style(tone: UiTone) -> ToneStyle {
    match tone {
        UiTone::Neutral => ToneStyle {
            bg: BUTTON_BG,
            border: BORDER,
            text: TEXT,
            hover_bg: BUTTON_HOVER,
        },
        UiTone::Muted => ToneStyle {
            bg: PILL_MUTED_BG,
            border: BORDER,
            text: MUTED,
            hover_bg: BUTTON_HOVER,
        },
        UiTone::Active => ToneStyle {
            bg: SELECTED,
            border: AIRCRAFT_SELECTED,
            text: AIRCRAFT_SELECTED,
            hover_bg: ACTIVE_HOVER_BG,
        },
        UiTone::Info => ToneStyle {
            bg: INFO_BG,
            border: ANCHOR_MAIN,
            text: ANCHOR_MAIN,
            hover_bg: INFO_HOVER_BG,
        },
        UiTone::Warning => ToneStyle {
            bg: WARNING_BG,
            border: ANCHOR_HOVERED,
            text: ANCHOR_HOVERED,
            hover_bg: WARNING_HOVER_BG,
        },
        UiTone::Orange => ToneStyle {
            bg: VECTOR_ORANGE_BG,
            border: VECTOR_ORANGE,
            text: VECTOR_ORANGE,
            hover_bg: VECTOR_ORANGE_HOVER_BG,
        },
        UiTone::Danger => ToneStyle {
            bg: DANGER_BG,
            border: SID_MISMATCH_CORAL,
            text: SID_MISMATCH_CORAL,
            hover_bg: DANGER_HOVER_BG,
        },
    }
}

#[must_use]
pub(crate) const fn tone_text_color(tone: UiTone) -> u32 {
    tone_style(tone).text
}

#[must_use]
pub(crate) const fn disabled_style() -> ToneStyle {
    ToneStyle {
        bg: BUTTON_DISABLED_BG,
        border: BUTTON_DISABLED_BORDER,
        text: BUTTON_DISABLED_TEXT,
        hover_bg: BUTTON_DISABLED_BG,
    }
}

/// Size density for [`action_button`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ButtonSize {
    Regular,
    Compact,
}

/// Shared action button respecting `enabled`, semantic [`UiTone`], and consistent hover/click states.
pub(crate) fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tone: UiTone,
    enabled: bool,
    size: ButtonSize,
    flex_fill: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let style = if enabled {
        tone_style(tone)
    } else {
        disabled_style()
    };
    let (px_pad, py_pad) = match size {
        ButtonSize::Regular => (px(8.0), px(4.0)),
        ButtonSize::Compact => (px(6.0), px(2.0)),
    };
    div()
        .id(id)
        .when(flex_fill, |el| el.flex_1())
        .flex()
        .items_center()
        .justify_center()
        .px(px_pad)
        .py(py_pad)
        .rounded_sm()
        .border_1()
        .bg(rgb(style.bg))
        .border_color(rgb(style.border))
        .text_xs()
        .text_color(rgb(style.text))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(move |hover| hover.bg(rgb(style.hover_bg)))
                .on_click(on_click)
        })
        .child(label.into())
}

/// Shared `"×"` close button used by overlay and popover headers.
pub(crate) fn close_button(
    id: impl Into<ElementId>,
    compact: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let side = if compact { px(18.0) } else { px(20.0) };
    div()
        .id(id)
        .w(side)
        .h(side)
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .when(compact, |el| el.text_xs())
        .when(!compact, |el| el.text_sm())
        .text_color(rgb(MUTED))
        .cursor_pointer()
        .hover(|button| button.bg(rgb(BUTTON_BG)).text_color(rgb(TEXT)))
        .on_click(on_click)
        .child("×")
}

/// Shared floating overlay / popover container that occludes map pointer and wheel events.
pub(crate) fn auto_overlay_shell(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .occlude()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
}

/// Shared fixed-width floating overlay / popover container.
pub(crate) fn overlay_shell(id: impl Into<ElementId>, width: Pixels) -> Stateful<Div> {
    auto_overlay_shell(id).w(width)
}

/// Shared single-row header with truncated muted title and `"×"` close button.
pub(crate) fn popover_header(
    title: impl Into<SharedString>,
    close_id: impl Into<ElementId>,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .truncate()
                .child(title.into()),
        )
        .child(close_button(close_id, false, on_close))
}

/// Compact clickable prefix+value chip (e.g. `HDG 360°`, `ALT 3000 ft`, `SPD Normal`).
pub(crate) fn value_chip(
    id: impl Into<ElementId>,
    prefix: &'static str,
    value: SharedString,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py(px(2.0))
        .rounded_sm()
        .border_1()
        .bg(rgb(BUTTON_BG))
        .border_color(rgb(if active { VECTOR_ORANGE } else { BORDER }))
        .text_xs()
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|el| el.bg(rgb(BUTTON_HOVER)))
        .on_click(on_click)
        .child(div().text_color(rgb(MUTED)).child(prefix))
        .child(value)
}

/// Compact read-only status / category badge.
pub(crate) fn badge(label: impl Into<SharedString>, tone: UiTone) -> Div {
    let style = tone_style(tone);
    div()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(1.0))
        .rounded_sm()
        .border_1()
        .bg(rgb(style.bg))
        .border_color(rgb(style.border))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(style.text))
        .child(label.into())
}

/// Top-bordered panel section with a muted uppercase header.
pub(crate) fn section(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .border_t_1()
        .border_color(rgb(BORDER))
        .pt_2()
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .truncate()
                .child(title.into()),
        )
}

/// Muted informational note for empty lists or disabled sections.
pub(crate) fn empty_note(text: impl Into<SharedString>) -> Div {
    div()
        .px_3()
        .py_2()
        .text_xs()
        .text_color(rgb(MUTED))
        .child(text.into())
}

/// Arranges `items` into equal-width flex rows of `columns` entries each.
pub(crate) fn button_grid<T, E: IntoElement>(
    items: &[T],
    columns: usize,
    render_item: impl Fn(usize, &T) -> E,
) -> Vec<Div> {
    items
        .chunks(columns.max(1))
        .enumerate()
        .map(|(row_idx, chunk)| {
            div()
                .flex()
                .gap_1()
                .children(chunk.iter().enumerate().map(|(col_idx, item)| {
                    render_item(row_idx * columns + col_idx, item)
                }))
        })
        .collect()
}
