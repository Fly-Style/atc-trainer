use super::anchors::{
    paint_anchors, ANCHOR_DIAMOND_RADIUS, ANCHOR_RADIUS, ANCHOR_SQUARE_HALF,
};
use crate::{
    core::map::{
        anchors::{classify_anchor_visual, AnchorMarkerShape, AnchorPaintMode},
        traffic::{dot_bounds, label_placement},
    },
    sector::{Airport, Anchor, LabelKind},
};
use gpui::{fill, point, px, rgb, size, App, Bounds, PathBuilder, Pixels, Point, TextRun, Window};
pub(super) fn paint_airport(
    airport: &Airport,
    anchors: &[Anchor],
    anchor_mode: AnchorPaintMode,
    project: impl Fn([f64; 2]) -> Point<Pixels> + Copy,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Bounds<Pixels>> {
    let left = bounds.left();
    let right = bounds.right();
    let top = bounds.top();
    let bottom = bounds.bottom();

    // Fills share the same transform as the linework and are painted beneath it,
    // culling polygons whose bounding boxes lie completely outside the viewport.
    let mut projected_fill: Vec<Point<Pixels>> = Vec::new();
    for fill in &airport.fills {
        let Some((&first, rest)) = fill.vertices.split_first() else {
            continue;
        };
        projected_fill.clear();
        let first_px = project(first);
        projected_fill.push(first_px);
        let (mut min_x, mut max_x) = (first_px.x, first_px.x);
        let (mut min_y, mut max_y) = (first_px.y, first_px.y);
        for &vertex in rest {
            let pt = project(vertex);
            min_x = min_x.min(pt.x);
            max_x = max_x.max(pt.x);
            min_y = min_y.min(pt.y);
            max_y = max_y.max(pt.y);
            projected_fill.push(pt);
        }
        if max_x < left || min_x > right || max_y < top || min_y > bottom {
            continue;
        }
        let mut path = PathBuilder::fill();
        path.move_to(first_px);
        for &vertex in &projected_fill[1..] {
            path.line_to(vertex);
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, rgb(fill.color));
        }
    }

    // Batch equal styles without heap-heavy BTreeMap nodes (there are at most 5 styles),
    // culling lines whose bounding boxes lie completely outside the viewport.
    let mut paths: Vec<((bool, u32), PathBuilder)> = Vec::with_capacity(6);
    for line in &airport.lines {
        let start = project(line.start);
        let end = project(line.end);
        if (start.x < left && end.x < left)
            || (start.x > right && end.x > right)
            || (start.y < top && end.y < top)
            || (start.y > bottom && end.y > bottom)
        {
            continue;
        }
        let key = (line.runway, line.color);
        let index = paths
            .iter()
            .position(|(k, _)| *k == key)
            .unwrap_or_else(|| {
                let index = paths.len();
                paths.push((
                    key,
                    PathBuilder::stroke(px(if line.runway { 1.35 } else { 0.9 })),
                ));
                index
            });
        let path = &mut paths[index].1;
        path.move_to(start);
        path.line_to(end);
    }
    paths.sort_unstable_by_key(|(key, _)| *key);
    for ((_, color), path) in paths {
        if let Ok(path) = path.build() {
            window.paint_path(path, rgb(color));
        }
    }
    let occupied = paint_labels(airport, anchors, project, bounds, window, cx);
    if !anchors.is_empty() {
        paint_anchors(anchors, anchor_mode, project, bounds, window, cx);
    }
    occupied
}

fn paint_labels(
    airport: &Airport,
    anchors: &[Anchor],
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Bounds<Pixels>> {
    let font = window.text_style().font();
    let mut occupied: Vec<_> = anchors
        .iter()
        .filter_map(|anchor| {
            let center = project(anchor.position);
            if !bounds.contains(&center) {
                return None;
            }
            let radius = match classify_anchor_visual(anchor).shape {
                AnchorMarkerShape::Circle => ANCHOR_RADIUS,
                AnchorMarkerShape::Diamond => ANCHOR_DIAMOND_RADIUS,
                AnchorMarkerShape::Square => ANCHOR_SQUARE_HALF,
            };
            Some(dot_bounds(center, px(radius)))
        })
        .collect();
    // Give the threshold designators first choice of space at every zoom level.
    for kind in [LabelKind::Runway, LabelKind::Stand] {
        let runway = kind == LabelKind::Runway;
        let font_size = px(if runway { 13.0 } else { 10.0 });
        let height = font_size + px(4.0);
        let color = rgb(if runway { 0xf0_f1_ed } else { 0xe0_ce_9c });
        for label in airport.labels.iter().filter(|label| label.kind == kind) {
            let anchor = project(label.position);
            if !bounds.contains(&anchor) {
                continue;
            }
            let run = TextRun {
                len: label.text.len(),
                font: font.clone(),
                color: color.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let text =
                window
                    .text_system()
                    .shape_line(label.text.clone(), font_size, &[run], None);
            let gap = px(match (runway, anchors.is_empty()) {
                (true, _) => 8.0,
                (false, true) => 4.0,
                (false, false) => ANCHOR_RADIUS + 1.0,
            });
            let dimensions = size(text.width + px(6.0), height);
            let Some(label_bounds) = label_placement(anchor, dimensions, gap, bounds, &occupied)
            else {
                continue;
            };
            occupied.push(label_bounds);
            if !runway
                && !occupied
                    .iter()
                    .any(|label_bounds| label_bounds.contains(&anchor))
            {
                window.paint_quad(fill(
                    Bounds::new(anchor - point(px(1.0), px(1.0)), size(px(2.0), px(2.0))),
                    color,
                ));
            }
            window.paint_quad(fill(label_bounds, gpui::rgba(0x0a0b_0be8)));
            let _ = text.paint(
                label_bounds.origin + point(px(3.0), px(0.0)),
                height,
                window,
                cx,
            );
        }
    }
    occupied
}
