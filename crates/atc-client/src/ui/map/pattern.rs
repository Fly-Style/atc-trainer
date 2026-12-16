use std::f32::consts::TAU;

use gpui::{point, px, rgb, rgba, Bounds, PathBuilder, Pixels, Point, Window};

use crate::{
    core::map::pattern_overlay::PatternCircuitOverlay,
    ui::theme::{ANCHOR_MAIN, PATTERN_CIRCUIT, ROUTE_AMBER},
};

const DASH_LENGTH_PX: f32 = 8.0;
const GAP_LENGTH_PX: f32 = 5.0;
const CHEVRON_SIZE_PX: f32 = 5.5;
const ORBIT_SEGMENTS: usize = 24;

pub(super) fn paint_traffic_patterns(
    overlays: &[PatternCircuitOverlay],
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if overlays.is_empty() {
        return;
    }

    for overlay in overlays {
        let mut base_dashed = PathBuilder::stroke(px(1.3));
        let mut base_has_path = false;
        let mut active_stroke = PathBuilder::stroke(px(2.4));
        let mut active_has_path = false;
        let mut chevron_base = PathBuilder::stroke(px(1.4));
        let mut chevron_base_has = false;
        let mut chevron_active = PathBuilder::stroke(px(2.2));
        let mut chevron_active_has = false;

        let all_legs = [
            (
                overlay.segments[0].start,
                overlay.segments[0].end,
                overlay.segments[0].active,
            ),
            (
                overlay.segments[1].start,
                overlay.segments[1].end,
                overlay.segments[1].active,
            ),
            (
                overlay.segments[2].start,
                overlay.segments[2].end,
                overlay.segments[2].active,
            ),
            (
                overlay.segments[3].start,
                overlay.segments[3].end,
                overlay.segments[3].active,
            ),
            (overlay.final_start, overlay.final_end, overlay.final_active),
        ];

        for (start_m, end_m, active) in all_legs {
            let start = project(start_m);
            let end = project(end_m);
            if !segment_intersects_bounds(start, end, bounds) {
                continue;
            }
            if active {
                active_stroke.move_to(start);
                active_stroke.line_to(end);
                active_has_path = true;
                if add_chevron(&mut chevron_active, start, end) {
                    chevron_active_has = true;
                }
            } else {
                if add_dashed_segment(&mut base_dashed, start, end, DASH_LENGTH_PX, GAP_LENGTH_PX) {
                    base_has_path = true;
                }
                if add_chevron(&mut chevron_base, start, end) {
                    chevron_base_has = true;
                }
            }
        }

        if base_has_path {
            if let Ok(path) = base_dashed.build() {
                window.paint_path(path, rgba((PATTERN_CIRCUIT << 8) | 0xb8));
            }
        }
        if chevron_base_has {
            if let Ok(path) = chevron_base.build() {
                window.paint_path(path, rgb(PATTERN_CIRCUIT));
            }
        }
        if active_has_path {
            if let Ok(path) = active_stroke.build() {
                window.paint_path(path, rgb(ANCHOR_MAIN));
            }
        }
        if chevron_active_has {
            if let Ok(path) = chevron_active.build() {
                window.paint_path(path, rgb(ANCHOR_MAIN));
            }
        }

        if let Some(ext) = overlay.extension_cue.as_ref() {
            let start = project(ext.start);
            let end = project(ext.end);
            if segment_intersects_bounds(start, end, bounds) {
                let mut ext_path = PathBuilder::stroke(px(2.0));
                if add_dashed_segment(&mut ext_path, start, end, 6.0, 4.0) {
                    let _ = add_chevron(&mut ext_path, start, end);
                    if let Ok(path) = ext_path.build() {
                        window.paint_path(path, rgb(ROUTE_AMBER));
                    }
                }
            }
        }

        if let Some(orbit) = overlay.orbit_cue.as_ref() {
            let center_pt = project(orbit.center);
            let edge_pt = project([orbit.center[0] + orbit.radius_m, orbit.center[1]]);
            let radius_px = segment_length_px(center_pt, edge_pt).max(10.0);
            let mut ring = PathBuilder::stroke(px(1.8));
            for i in 0..ORBIT_SEGMENTS {
                if i % 2 != 0 {
                    continue;
                }
                let a0 = TAU * (i as f32) / (ORBIT_SEGMENTS as f32);
                let a1 = TAU * ((i + 1) as f32) / (ORBIT_SEGMENTS as f32);
                let p0 = center_pt + point(px(a0.cos() * radius_px), px(a0.sin() * radius_px));
                let p1 = center_pt + point(px(a1.cos() * radius_px), px(a1.sin() * radius_px));
                ring.move_to(p0);
                ring.line_to(p1);
            }
            if let Ok(path) = ring.build() {
                window.paint_path(path, rgb(ROUTE_AMBER));
            }
        }
    }
}

fn segment_length_px(start: Point<Pixels>, end: Point<Pixels>) -> f32 {
    let dx = f32::from(end.x - start.x);
    let dy = f32::from(end.y - start.y);
    dx.hypot(dy)
}

fn segment_intersects_bounds(
    start: Point<Pixels>,
    end: Point<Pixels>,
    bounds: Bounds<Pixels>,
) -> bool {
    let min_x = start.x.min(end.x);
    let max_x = start.x.max(end.x);
    let min_y = start.y.min(end.y);
    let max_y = start.y.max(end.y);
    !(max_x < bounds.left()
        || min_x > bounds.right()
        || max_y < bounds.top()
        || min_y > bounds.bottom())
}

fn add_dashed_segment(
    path: &mut PathBuilder,
    start: Point<Pixels>,
    end: Point<Pixels>,
    dash_px: f32,
    gap_px: f32,
) -> bool {
    let dx = f32::from(end.x - start.x);
    let dy = f32::from(end.y - start.y);
    let total = dx.hypot(dy);
    if total < 1.0 {
        return false;
    }
    let ux = dx / total;
    let uy = dy / total;
    let stride = dash_px + gap_px;
    let mut dist = 0.0;
    while dist < total {
        let seg_end = (dist + dash_px).min(total);
        path.move_to(start + point(px(ux * dist), px(uy * dist)));
        path.line_to(start + point(px(ux * seg_end), px(uy * seg_end)));
        dist += stride;
    }
    true
}

fn add_chevron(path: &mut PathBuilder, start: Point<Pixels>, end: Point<Pixels>) -> bool {
    let dx = f32::from(end.x - start.x);
    let dy = f32::from(end.y - start.y);
    let total = dx.hypot(dy);
    if total < 22.0 {
        return false;
    }
    let ux = dx / total;
    let uy = dy / total;
    let nx = -uy;
    let ny = ux;
    let tip = start + point(px(dx * 0.5), px(dy * 0.5));
    let wing_back = CHEVRON_SIZE_PX;
    let wing_half = CHEVRON_SIZE_PX * 0.65;
    let left_wing = tip
        + point(
            px(-ux * wing_back + nx * wing_half),
            px(-uy * wing_back + ny * wing_half),
        );
    let right_wing = tip
        + point(
            px(-ux * wing_back - nx * wing_half),
            px(-uy * wing_back - ny * wing_half),
        );
    path.move_to(left_wing);
    path.line_to(tip);
    path.line_to(right_wing);
    true
}
