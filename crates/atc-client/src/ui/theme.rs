use crate::core::instructor::transfer::ControlVisualState;
use gpui::{div, prelude::*, px, rgb, SharedString};

pub(crate) const MAP: u32 = 0x0a_0b_0b;
pub(crate) const PANEL: u32 = 0x17_1a_1b;
pub(crate) const BORDER: u32 = 0x33_38_39;
pub(crate) const TEXT: u32 = 0xe0_e4_e1;
pub(crate) const MUTED: u32 = 0xa3_ad_aa;
pub(crate) const SELECTED: u32 = 0x29_44_3b;
pub(crate) const SIDEBAR_ROW_HOVER: u32 = 0x30_3a_37;

pub(crate) const ANCHOR_STANDARD: u32 = 0x79_b6_b4;
pub(crate) const ANCHOR_MAIN: u32 = 0x5e_c6_e8;
pub(crate) const ANCHOR_TORA: u32 = 0x71_da_a1;
pub(crate) const ANCHOR_TDZ: u32 = 0xff_9f_68;
pub(crate) const ANCHOR_HOVERED: u32 = 0xff_c1_5c;
pub(crate) const ANCHOR_DIMMED: u32 = 0x42_50_50;

pub(crate) const AIRCRAFT_SELECTED: u32 = 0x71_da_a1;
pub(crate) const CONTROL_CYAN: u32 = 0x67_cd_e8;
pub(crate) const LABEL_BORDER_GROUND: u32 = 0xa0_70_3c;
pub(crate) const LABEL_BORDER_AIRBORNE: u32 = 0xb9_c0_c2;
pub(crate) const LABEL_WAKE: u32 = 0xff_e1_4d;
pub(crate) const ROUTE_AMBER: u32 = 0xff_c1_5c;
pub(crate) const VECTOR_ORANGE: u32 = 0xff_9f_43;
pub(crate) const VECTOR_ORANGE_BG: u32 = 0x3a_26_14;
pub(crate) const VECTOR_ORANGE_HOVER_BG: u32 = 0x4a_32_1a;

pub(crate) const CTR_BOUNDARY: u32 = 0x8f_d3_ff;
pub(crate) const VFR_POINT: u32 = 0x3d_8b_ff;
pub(crate) const PATTERN_CIRCUIT: u32 = 0x56_c8_a8;
pub(crate) const APPROACH_GATE: u32 = 0x9e_b4_b0;

pub(crate) const BUTTON_BG: u32 = 0x25_2a_2b;
pub(crate) const BUTTON_HOVER: u32 = 0x34_3b_3b;
pub(crate) const BUTTON_DISABLED: u32 = 0x1d_21_22;
pub(crate) const BUTTON_DISABLED_BG: u32 = 0x1c_20_21;
pub(crate) const BUTTON_DISABLED_BORDER: u32 = 0x2a_2e_2f;
pub(crate) const BUTTON_DISABLED_TEXT: u32 = 0x6c_75_73;

pub(crate) const ACTIVE_HOVER_BG: u32 = 0x33_54_49;
pub(crate) const INFO_BG: u32 = 0x1b_33_3c;
pub(crate) const INFO_HOVER_BG: u32 = 0x24_43_4f;
pub(crate) const WARNING_BG: u32 = 0x3a_2e_19;
pub(crate) const WARNING_HOVER_BG: u32 = 0x4a_3a_20;
pub(crate) const DANGER_BG: u32 = 0x35_20_20;
pub(crate) const DANGER_HOVER_BG: u32 = 0x47_29_29;
pub(crate) const PILL_MUTED_BG: u32 = 0x22_26_27;
pub(crate) const PILL_CYAN_BG: u32 = INFO_BG;
pub(crate) const SID_MISMATCH_CORAL: u32 = 0xff_7b_6b;

pub(crate) const LIST_ROW_HOVER: u32 = 0x21_26_27;
pub(crate) const LIST_ROW_BORDER: u32 = 0x21_25_26;
pub(crate) const LIST_HEADER_BG: u32 = 0x0012_1516;
pub(crate) const HINT_AMBER_BG: u32 = 0x33_29_17;

pub(crate) const ERROR_BG: u32 = 0x33_21_21;
pub(crate) const ERROR_TEXT: u32 = 0xff_c9_bd;

pub(crate) const INPUT_BG: u32 = 0x10_13_13;
pub(crate) const INPUT_FOCUS_BORDER: u32 = 0x62_92_84;
pub(crate) const INPUT_SELECTION: u32 = 0x33_59_4d;

/// Maps an aircraft's logical [`ControlVisualState`] to its theme RGB accent color.
#[must_use]
pub(crate) const fn control_accent_rgb(state: ControlVisualState) -> u32 {
    match state {
        ControlVisualState::Free => TEXT,
        ControlVisualState::Assumed => AIRCRAFT_SELECTED,
        ControlVisualState::PendingInbound => ROUTE_AMBER,
        ControlVisualState::PendingOutbound | ControlVisualState::Transferred => CONTROL_CYAN,
    }
}

pub(crate) fn error_banner(error: SharedString) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .max_h(px(84.0))
        .id("load-error")
        .overflow_y_scroll()
        .px_3()
        .py_2()
        .bg(rgb(ERROR_BG))
        .text_color(rgb(ERROR_TEXT))
        .child(error)
}

pub(crate) fn toolbar_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .bg(rgb(BUTTON_BG))
        .border_1()
        .border_color(rgb(BORDER))
        .hover(|button| button.bg(rgb(BUTTON_HOVER)))
        .cursor_pointer()
        .child(label)
}
