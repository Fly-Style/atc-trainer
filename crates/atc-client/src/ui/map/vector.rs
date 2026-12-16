use gpui::{point, px, rgb, rgba, Bounds, PathBuilder, Pixels, Point, Window};

use atc_shared::pattern::PatternDirection;

use crate::{
    core::instructor::vectoring::VectorOverlayModel,
    ui::theme::{AIRCRAFT_SELECTED, VECTOR_ORANGE},
};

const VECTOR_STROKE_PX: f32 = 2.6;
const ARROW_LENGTH_PX: f32 = 11.0;
const ARROW_HALF_WIDTH_PX: f32 = 5.0;
const TURN_ARC_RADIUS_PX: f32 = 34.0;
const CURRENT_HDG_TICK_PX: f32 = 42.0;

pub(super) fn paint_heading_vector(
    overlay: &VectorOverlayModel,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let origin = overlay.origin;
    let cursor = overlay.cursor;
    let dx = f32::from(cursor.x - origin.x);
    let dy = f32::from(cursor.y - origin.y);
    let len = dx.hypot(dy);
    if !len.is_finite() || len < 4.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;

    // Subtle current-heading reference tick around the aircraft so turn sweep is clear.
    let current_rad = overlay.current_heading_deg.to_radians();
    let (cur_sin, cur_cos) = current_rad.sin_cos();
    let cur_tip = point(
        origin.x + px(cur_sin * CURRENT_HDG_TICK_PX),
        origin.y - px(cur_cos * CURRENT_HDG_TICK_PX),
    );
    let mut ref_tick = PathBuilder::stroke(px(1.3));
    ref_tick.move_to(origin);
    ref_tick.line_to(cur_tip);
    if let Ok(path) = ref_tick.build() {
        window.paint_path(path, rgba((AIRCRAFT_SELECTED << 8) | 0x88));
    }

    // Optional curved turn-direction arc from current heading to target heading.
    if let Some(turn_dir) = overlay.effective_turn {
        paint_turn_arc(
            origin,
            overlay.current_heading_deg,
            f32::from(overlay.target_heading_deg % 360),
            turn_dir,
            window,
        );
    }

    // Solid orange vector line from aircraft to mouse cursor.
    let line_end = if len > ARROW_LENGTH_PX {
        point(
            cursor.x - px(ux * (ARROW_LENGTH_PX * 0.65)),
            cursor.y - px(uy * (ARROW_LENGTH_PX * 0.65)),
        )
    } else {
        cursor
    };
    let mut line = PathBuilder::stroke(px(VECTOR_STROKE_PX));
    line.move_to(origin);
    line.line_to(line_end);
    if let Ok(path) = line.build() {
        window.paint_path(path, rgb(VECTOR_ORANGE));
    }

    // Solid orange filled arrowhead at the cursor tip.
    let base_x = f32::from(cursor.x) - ux * ARROW_LENGTH_PX;
    let base_y = f32::from(cursor.y) - uy * ARROW_LENGTH_PX;
    let perp_x = -uy * ARROW_HALF_WIDTH_PX;
    let perp_y = ux * ARROW_HALF_WIDTH_PX;
    let mut head = PathBuilder::fill();
    head.move_to(cursor);
    head.line_to(point(px(base_x + perp_x), px(base_y + perp_y)));
    head.line_to(point(px(base_x - perp_x), px(base_y - perp_y)));
    head.close();
    if let Ok(path) = head.build() {
        window.paint_path(path, rgb(VECTOR_ORANGE));
    }

    // Subtle orange origin ring on the vectored aircraft.
    if bounds.contains(&origin) {
        let mut ring = PathBuilder::stroke(px(1.5));
        let segments = 20;
        for step in 0..=segments {
            let angle = (step as f32 / segments as f32) * std::f32::consts::TAU;
            let pt = point(
                origin.x + px(angle.cos() * 11.0),
                origin.y + px(angle.sin() * 11.0),
            );
            if step == 0 {
                ring.move_to(pt);
            } else {
                ring.line_to(pt);
            }
        }
        if let Ok(path) = ring.build() {
            window.paint_path(path, rgba((VECTOR_ORANGE << 8) | 0xb0));
        }
    }
}

fn paint_turn_arc(
    origin: Point<Pixels>,
    current_deg: f32,
    target_deg: f32,
    turn_dir: PatternDirection,
    window: &mut Window,
) {
    let cw = atc_shared::geo::clockwise_angle_deg(f64::from(current_deg), f64::from(target_deg))
        as f32;
    let sweep_deg = match turn_dir {
        PatternDirection::Right => cw,
        PatternDirection::Left => cw - 360.0,
    };
    if sweep_deg.abs() < 3.0 {
        return;
    }
    let steps = ((sweep_deg.abs() / 12.0).ceil() as usize).clamp(4, 32);
    let mut arc = PathBuilder::stroke(px(1.6));
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let deg = current_deg + sweep_deg * frac;
        let (sin_a, cos_a) = deg.to_radians().sin_cos();
        let pt = point(
            origin.x + px(sin_a * TURN_ARC_RADIUS_PX),
            origin.y - px(cos_a * TURN_ARC_RADIUS_PX),
        );
        if i == 0 {
            arc.move_to(pt);
        } else {
            arc.line_to(pt);
        }
    }
    if let Ok(path) = arc.build() {
        window.paint_path(path, rgba((VECTOR_ORANGE << 8) | 0xcc));
    }
}
