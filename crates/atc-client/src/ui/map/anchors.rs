use super::aircraft::paint_closed_polygon;
use crate::ui::theme::{
    ANCHOR_DIMMED, ANCHOR_HOVERED, ANCHOR_MAIN, ANCHOR_STANDARD, ANCHOR_TDZ, ANCHOR_TORA, MAP,
    PANEL, TEXT,
};
use crate::{
    core::map::{
        anchors::{
            anchor_marker_style, anchor_tooltip, map_anchor_at, supports_pushback,
            supports_runway_landing, supports_taxi, AnchorFilter, AnchorMarkerShape,
            AnchorMarkerStyle, AnchorPaintMode, AnchorStroke, AnchorTone,
        },
        traffic::{dot_bounds, label_placement},
    },
    sector::Anchor,
};
use gpui::{fill, point, px, rgb, size, App, Bounds, Pixels, Point, TextRun, Window};
pub(super) const ANCHOR_RADIUS: f32 = 3.5;
const ANCHOR_HOVERED_RADIUS: f32 = 5.5;
pub(super) const ANCHOR_DIAMOND_RADIUS: f32 = 4.5;
const ANCHOR_HOVERED_DIAMOND_RADIUS: f32 = 6.5;
pub(super) const ANCHOR_SQUARE_HALF: f32 = 4.0;
const ANCHOR_HOVERED_SQUARE_HALF: f32 = 6.0;
pub(super) fn paint_anchors(
    anchors: &[Anchor],
    mode: AnchorPaintMode,
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let hovered = match mode {
        AnchorPaintMode::Normal => map_anchor_at(
            anchors,
            &project,
            window.mouse_position(),
            bounds,
            AnchorFilter::All,
        ),
        AnchorPaintMode::PickingPushback {
            selected_target: None,
        } => map_anchor_at(
            anchors,
            &project,
            window.mouse_position(),
            bounds,
            AnchorFilter::PushbackOnly,
        ),
        // Suppress map hover detection and tooltips while the heading popover is open.
        AnchorPaintMode::PickingPushback {
            selected_target: Some(_),
        } => None,
        AnchorPaintMode::PickingRoute => map_anchor_at(
            anchors,
            &project,
            window.mouse_position(),
            bounds,
            AnchorFilter::TaxiOnly,
        ),
        AnchorPaintMode::PickingLanding => map_anchor_at(
            anchors,
            &project,
            window.mouse_position(),
            bounds,
            AnchorFilter::TdzOnly,
        ),
    };

    let mut paint_one = |anchor: &Anchor, emphasized: bool| {
        let center = project(anchor.position);
        if bounds.contains(&center) {
            paint_anchor_marker(
                center,
                anchor_marker_style(anchor, mode, emphasized),
                window,
            );
        }
    };

    match mode {
        AnchorPaintMode::Normal => {
            for anchor in anchors {
                paint_one(anchor, false);
            }
        }
        AnchorPaintMode::PickingPushback { .. } => {
            // Paint dimmed non-pushback anchors first so highlighted targets always stay on top.
            for anchor in anchors.iter().filter(|anchor| !supports_pushback(anchor)) {
                paint_one(anchor, false);
            }
            for anchor in anchors.iter().filter(|anchor| supports_pushback(anchor)) {
                paint_one(anchor, false);
            }
        }
        AnchorPaintMode::PickingRoute => {
            // Paint dimmed non-taxi anchors first so taxi-capable targets always stay on top.
            for anchor in anchors.iter().filter(|anchor| !supports_taxi(anchor)) {
                paint_one(anchor, false);
            }
            for anchor in anchors.iter().filter(|anchor| supports_taxi(anchor)) {
                paint_one(anchor, false);
            }
        }
        AnchorPaintMode::PickingLanding => {
            // Paint dimmed non-TDZ anchors first so valid TDZ landing targets stay on top.
            for anchor in anchors
                .iter()
                .filter(|anchor| !supports_runway_landing(anchor))
            {
                paint_one(anchor, false);
            }
            for anchor in anchors
                .iter()
                .filter(|anchor| supports_runway_landing(anchor))
            {
                paint_one(anchor, false);
            }
        }
    }

    if let AnchorPaintMode::PickingPushback {
        selected_target: Some(index),
    } = mode
    {
        if let Some(anchor) = anchors.get(index) {
            paint_one(anchor, true);
        }
    }

    if let Some(anchor) = hovered.and_then(|index| anchors.get(index)) {
        let center = project(anchor.position);
        paint_anchor_marker(center, anchor_marker_style(anchor, mode, true), window);

        let tooltip = anchor_tooltip(anchor);
        let run = TextRun {
            len: tooltip.len(),
            font: window.text_style().font(),
            color: rgb(ANCHOR_HOVERED).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = window
            .text_system()
            .shape_line(tooltip.into(), px(12.0), &[run], None);
        let height = px(22.0);
        let dimensions = size(text.width + px(12.0), height);
        if let Some(label) = label_placement(center, dimensions, px(10.0), bounds, &[]) {
            window.paint_quad(
                fill(label, rgb(PANEL))
                    .corner_radii(px(4.0))
                    .border_widths(px(1.0))
                    .border_color(rgb(ANCHOR_HOVERED)),
            );
            let _ = text.paint(label.origin + point(px(6.0), px(0.0)), height, window, cx);
        }
    }
}

const fn anchor_tone_rgb(tone: AnchorTone) -> u32 {
    match tone {
        AnchorTone::Standard => ANCHOR_STANDARD,
        AnchorTone::Main => ANCHOR_MAIN,
        AnchorTone::Tora => ANCHOR_TORA,
        AnchorTone::Tdz => ANCHOR_TDZ,
        AnchorTone::Hovered => ANCHOR_HOVERED,
        AnchorTone::Dimmed => ANCHOR_DIMMED,
    }
}

const fn anchor_stroke_rgb(stroke: AnchorStroke) -> u32 {
    match stroke {
        AnchorStroke::Map => MAP,
        AnchorStroke::Highlight => TEXT,
    }
}

fn paint_anchor_marker(center: Point<Pixels>, style: AnchorMarkerStyle, window: &mut Window) {
    let color_rgb = anchor_tone_rgb(style.tone);
    let stroke_rgb = anchor_stroke_rgb(style.stroke);
    match style.shape {
        AnchorMarkerShape::Circle => {
            let radius = px(if style.enlarged {
                ANCHOR_HOVERED_RADIUS
            } else {
                ANCHOR_RADIUS
            });
            paint_anchor_dot(center, radius, color_rgb, stroke_rgb, window);
        }
        AnchorMarkerShape::Diamond => {
            let radius = px(if style.enlarged {
                ANCHOR_HOVERED_DIAMOND_RADIUS
            } else {
                ANCHOR_DIAMOND_RADIUS
            });
            let diamond = [
                center + point(px(0.0), -radius),
                center + point(radius, px(0.0)),
                center + point(px(0.0), radius),
                center + point(-radius, px(0.0)),
            ];
            let stroke_width = px(if style.stroke == AnchorStroke::Highlight {
                1.5
            } else {
                1.0
            });
            paint_closed_polygon(
                &diamond,
                rgb(color_rgb),
                rgb(stroke_rgb),
                stroke_width,
                window,
            );
        }
        AnchorMarkerShape::Square => {
            let half = px(if style.enlarged {
                ANCHOR_HOVERED_SQUARE_HALF
            } else {
                ANCHOR_SQUARE_HALF
            });
            let border = px(if style.stroke == AnchorStroke::Highlight {
                1.5
            } else {
                1.0
            });
            window.paint_quad(
                fill(dot_bounds(center, half), rgb(color_rgb))
                    .corner_radii(px(1.5))
                    .border_widths(border)
                    .border_color(rgb(stroke_rgb)),
            );
        }
    }
}

fn paint_anchor_dot(
    center: Point<Pixels>,
    radius: Pixels,
    color: u32,
    stroke: u32,
    window: &mut Window,
) {
    window.paint_quad(
        fill(dot_bounds(center, radius), rgb(color))
            .corner_radii(radius)
            .border_widths(px(1.0))
            .border_color(rgb(stroke)),
    );
}
