use gpui::{point, px, rgb, PathBuilder, Pixels, Point, Window};

use crate::{core::map::approach_gate::ApproachGate, ui::theme::APPROACH_GATE};

const GATE_STROKE_WIDTH: f32 = 1.0;
const RANGE_TICK_HALF_LENGTH: f32 = 4.0;
const FIVE_NM_TICK_HALF_LENGTH: f32 = 7.0;

pub(super) fn paint_approach_gates(
    gates: &[ApproachGate],
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    window: &mut Window,
) {
    if gates.is_empty() {
        return;
    }
    let mut path = PathBuilder::stroke(px(GATE_STROKE_WIDTH));
    for gate in gates {
        let Some(&end) = gate.range_marks.last() else {
            continue;
        };
        let threshold = project(gate.threshold);
        let end = project(end);
        let (dx, dy) = (
            f32::from(end.x - threshold.x),
            f32::from(end.y - threshold.y),
        );
        let length = dx.hypot(dy);
        if length < 1.0 {
            continue;
        }
        let normal = (-dy / length, dx / length);
        path.move_to(threshold);
        path.line_to(end);
        for (index, &mark) in gate.range_marks.iter().enumerate() {
            let half_length = if (index + 1) % 5 == 0 {
                FIVE_NM_TICK_HALF_LENGTH
            } else {
                RANGE_TICK_HALF_LENGTH
            };
            let offset = point(px(normal.0 * half_length), px(normal.1 * half_length));
            let center = project(mark);
            path.move_to(center - offset);
            path.line_to(center + offset);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(APPROACH_GATE));
    }
}
