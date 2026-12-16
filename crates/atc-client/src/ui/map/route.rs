use gpui::{fill, point, px, rgb, App, Bounds, PathBuilder, Pixels, Point, TextRun, Window};

use crate::{
    core::{
        instructor::route::{project_route_overlay, waypoint_number_label, RouteOverlayModel},
        map::traffic::dot_bounds,
    },
    ui::theme::{MAP, ROUTE_AMBER},
};

const ROUTE_STROKE_WIDTH: f32 = 2.0;
const ROUTE_BADGE_RADIUS: f32 = 9.0;
const ROUTE_BADGE_FONT_SIZE: f32 = 11.0;
const ROUTE_BADGE_LINE_HEIGHT: f32 = 13.0;

pub(super) fn paint_route(
    route: &RouteOverlayModel,
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let projected = project_route_overlay(route, project);
    let left = bounds.left();
    let right = bounds.right();
    let top = bounds.top();
    let bottom = bounds.bottom();

    let mut stroke = PathBuilder::stroke(px(ROUTE_STROKE_WIDTH));
    let mut has_segments = false;
    for &[start, end] in projected.polyline.array_windows::<2>() {
        if (start.x < left && end.x < left)
            || (start.x > right && end.x > right)
            || (start.y < top && end.y < top)
            || (start.y > bottom && end.y > bottom)
        {
            continue;
        }
        stroke.move_to(start);
        stroke.line_to(end);
        has_segments = true;
    }
    if has_segments {
        if let Ok(path) = stroke.build() {
            window.paint_path(path, rgb(ROUTE_AMBER));
        }
    }

    let badge_radius = px(ROUTE_BADGE_RADIUS);
    let badge_font_size = px(ROUTE_BADGE_FONT_SIZE);
    let badge_line_height = px(ROUTE_BADGE_LINE_HEIGHT);
    let font = window.text_style().font();
    let badge_color = rgb(ROUTE_AMBER);

    for waypoint in projected.waypoints {
        if waypoint.center.x + badge_radius < left
            || waypoint.center.x - badge_radius > right
            || waypoint.center.y + badge_radius < top
            || waypoint.center.y - badge_radius > bottom
        {
            continue;
        }
        window.paint_quad(
            fill(dot_bounds(waypoint.center, badge_radius), rgb(MAP))
                .corner_radii(badge_radius)
                .border_widths(px(1.5))
                .border_color(badge_color),
        );
        let label = waypoint_number_label(waypoint.number);
        let run = TextRun {
            len: label.len(),
            font: font.clone(),
            color: badge_color.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(label, badge_font_size, &[run], None);
        let text_origin =
            waypoint.center - point(shaped.width / 2.0, badge_line_height / 2.0);
        let _ = shaped.paint(text_origin, badge_line_height, window, cx);
    }
}
