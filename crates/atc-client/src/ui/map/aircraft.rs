use crate::core::map::{
    camera::{pixel_point, project_map_point, SectorTransform},
    silhouettes,
    traffic::{self, dot_bounds, polygon_bounds},
};
use crate::ui::theme::{
    control_accent_rgb, AIRCRAFT_SELECTED, LABEL_BORDER_AIRBORNE, LABEL_BORDER_GROUND, LABEL_WAKE,
    MAP, TEXT,
};
use atc_shared::ids::AircraftId;
use gpui::{
    fill, point, px, rgb, size, App, Bounds, PathBuilder, Pixels, Point, Size, TextRun, Window,
};

pub(super) struct AircraftPaintViewport {
    pub transform: SectorTransform,
    pub bounds: Bounds<Pixels>,
}

struct PreparedAircraft {
    aircraft_id: AircraftId,
    center: Point<Pixels>,
    velocity_end: Option<Point<Pixels>>,
    vertices: [Point<Pixels>; silhouettes::SILHOUETTE_VERTEX_COUNT],
    vertex_count: usize,
    silhouette_bounds: Bounds<Pixels>,
    color: gpui::Rgba,
    style: LabelStyle,
    /// Box size of the default (collapsed) label, used for placement.
    dimensions: Size<Pixels>,
    /// Box size of the painted label: larger than `dimensions` while hovered.
    painted_dimensions: Size<Pixels>,
    label: Option<Bounds<Pixels>>,
}

struct LabelStyle {
    border: gpui::Rgba,
    text_inset: Point<Pixels>,
    rows: Vec<(gpui::ShapedLine, Pixels)>,
}

fn prepare_aircraft(
    traffic: Vec<traffic::TrafficRenderItem>,
    hovered: Option<&AircraftId>,
    viewport: &AircraftPaintViewport,
    window: &Window,
) -> Vec<PreparedAircraft> {
    let font = window.text_style().font();
    let run = |len: usize, color: gpui::Rgba| TextRun {
        len,
        font: font.clone(),
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let style = |label: traffic::AircraftLabel, accent: gpui::Rgba| {
        let mut width = px(0.0);
        let text_inset = label.text_inset();
        let border = match label.surface {
            traffic::LabelSurface::Ground => rgb(LABEL_BORDER_GROUND),
            traffic::LabelSurface::Airborne => rgb(LABEL_BORDER_AIRBORNE),
        };
        let row_heights: f32 = label
            .rows
            .iter()
            .map(|row| row.font.line_height_px())
            .sum::<f32>()
            + traffic::LABEL_LINE_GAP_PX * label.rows.len().saturating_sub(1) as f32;
        let right_inset_px = if label.compact { 4.0 } else { 5.0 };
        let rows = label
            .rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let color = if index == 0 { accent } else { rgb(TEXT) };
                let mut runs = [run(0, color), run(0, color), run(0, color)];
                let mut count = 0;
                let mut push_run = |len: usize, run_color: gpui::Rgba| {
                    if len > 0 {
                        runs[count] = run(len, run_color);
                        count += 1;
                    }
                };
                match row.wake {
                    Some(wake) => {
                        push_run(wake.start, color);
                        push_run(wake.len(), rgb(LABEL_WAKE));
                        push_run(row.text.len() - wake.end, color);
                    }
                    None => push_run(row.text.len(), color),
                }
                let line = window.text_system().shape_line(
                    row.text.into(),
                    px(row.font.size_px()),
                    &runs[..count],
                    None,
                );
                width = width.max(line.width);
                (line, px(row.font.line_height_px()))
            })
            .collect();
        let dimensions = size(
            width + text_inset.x + px(right_inset_px),
            px(row_heights) + text_inset.y * 2.0,
        );
        (
            LabelStyle {
                border,
                text_inset,
                rows,
            },
            dimensions,
        )
    };

    traffic
        .into_iter()
        .filter_map(|item| {
            let projected = silhouettes::project(
                item.aircraft_model,
                item.position_m,
                item.heading_deg,
                viewport.transform,
            );
            let mut vertices = [Point::default(); silhouettes::SILHOUETTE_VERTEX_COUNT];
            let projected_vertices = projected.vertices();
            let vertex_count = projected_vertices.len();
            for (slot, &vertex) in vertices.iter_mut().zip(projected_vertices) {
                *slot = pixel_point(viewport.bounds.origin, vertex);
            }
            let silhouette_bounds = polygon_bounds(&vertices[..vertex_count], px(1.0));
            if !viewport.bounds.intersects(&silhouette_bounds) {
                return None;
            }
            let center =
                project_map_point(viewport.transform, viewport.bounds.origin, item.position_m);
            let velocity_end = item
                .one_minute_vector_end_m
                .map(|end| project_map_point(viewport.transform, viewport.bounds.origin, end));
            let color = rgb(control_accent_rgb(item.control_state));
            let is_hovered = hovered == Some(&item.aircraft_id);
            let (collapsed, dimensions) = style(item.collapsed_label, color);
            let (style, painted_dimensions) = if is_hovered {
                style(item.expanded_label, color)
            } else {
                (collapsed, dimensions)
            };
            Some(PreparedAircraft {
                aircraft_id: item.aircraft_id,
                center,
                velocity_end,
                vertices,
                vertex_count,
                silhouette_bounds,
                color,
                style,
                dimensions,
                painted_dimensions,
                label: None,
            })
        })
        .collect()
}

pub(super) fn paint_aircraft(
    traffic: Vec<traffic::TrafficRenderItem>,
    layout: &mut traffic::TrafficLayout,
    selected_aircraft: Option<&AircraftId>,
    viewport: &AircraftPaintViewport,
    window: &mut Window,
    cx: &mut App,
) {
    let bounds = viewport.bounds;
    let mut prepared = prepare_aircraft(traffic, layout.hovered.as_ref(), viewport, window);
    if prepared.is_empty() {
        return;
    }

    let mut occupied = Vec::with_capacity(prepared.len() * 2);
    occupied.extend(prepared.iter().map(|entry| entry.silhouette_bounds));

    // Place user-positioned labels first so auto-placed labels stay clear of them.
    if !layout.label_offsets.is_empty() {
        for entry in &mut prepared {
            if let Some(offset) = layout.label_offsets.get(&entry.aircraft_id) {
                if let Some(label) = traffic::placed_label_from_offset(
                    entry.center,
                    offset,
                    entry.dimensions,
                    bounds,
                ) {
                    occupied.push(label);
                    entry.label = Some(label);
                }
            }
        }
    }
    for entry in &mut prepared {
        if entry.label.is_none() {
            if let Some(label) = traffic::default_label_placement(
                entry.silhouette_bounds,
                entry.dimensions,
                px(traffic::LABEL_DEFAULT_GAP_PX),
                bounds,
                &occupied,
            ) {
                occupied.push(label);
                entry.label = Some(label);
            }
        }
    }

    // A hovered label grows from the origin of its default placement, so the cursor stays on it.
    for entry in &mut prepared {
        if let Some(label) = &mut entry.label {
            *label = traffic::grow_label_in_place(*label, entry.painted_dimensions, bounds);
        }
    }

    paint_markers(&prepared, selected_aircraft, layout, window);

    // 3. Paint aircraft labels on top and record hit areas in paint order; the hovered label is last.
    if let Some(hovered) = layout.hovered.as_ref() {
        if let Some(index) = prepared
            .iter()
            .position(|entry| &entry.aircraft_id == hovered)
        {
            let entry = prepared.remove(index);
            prepared.push(entry);
        }
    }
    layout.labels.reserve(prepared.len());
    for entry in prepared {
        let Some(label) = entry.label else {
            continue;
        };
        window.paint_quad(
            fill(label, gpui::rgba(0x171a_1bf2))
                .border_widths(px(traffic::LABEL_BORDER_WIDTH_PX))
                .border_color(entry.style.border),
        );
        window.paint_quad(fill(
            Bounds::new(
                label.origin + point(px(1.0), px(1.0)),
                size(
                    px(traffic::LABEL_ACCENT_WIDTH_PX),
                    label.size.height - px(2.0),
                ),
            ),
            entry.color,
        ));
        let mut text_origin = label.origin + entry.style.text_inset;
        for (line, line_height) in &entry.style.rows {
            let _ = line.paint(text_origin, *line_height, window, cx);
            text_origin.y += *line_height + px(traffic::LABEL_LINE_GAP_PX);
        }
        layout.labels.push(traffic::RenderedAircraftLabel {
            aircraft_id: entry.aircraft_id,
            aircraft_center: entry.center,
            bounds: label,
        });
    }
}

fn paint_markers(
    prepared: &[PreparedAircraft],
    selected_aircraft: Option<&AircraftId>,
    layout: &mut traffic::TrafficLayout,
    window: &mut Window,
) {
    // 1. Paint all leader lines beneath silhouettes and label boxes in a single stroke batch.
    let mut leaders = PathBuilder::stroke(px(1.0));
    let mut has_leaders = false;
    for entry in prepared {
        if let Some(label) = entry.label {
            if let Some((start, end)) = traffic::leader_line_endpoints(entry.center, label) {
                leaders.move_to(start);
                leaders.line_to(end);
                has_leaders = true;
            }
        }
    }
    if has_leaders {
        if let Ok(path) = leaders.build() {
            window.paint_path(path, gpui::rgba(0xa3ad_aac8));
        }
    }

    // 1b. Paint 1-minute predicted movement vectors for airborne aircraft.
    for entry in prepared {
        let Some(end) = entry.velocity_end else {
            continue;
        };
        let delta = end - entry.center;
        if f32::from(delta.x).hypot(f32::from(delta.y)) < 2.0 {
            continue;
        }
        let mut vector = PathBuilder::stroke(px(1.5));
        vector.move_to(entry.center);
        vector.line_to(end);
        if let Ok(path) = vector.build() {
            let color = gpui::Rgba {
                a: 0.85,
                ..entry.color
            };
            window.paint_path(path, color);
        }
    }

    // Paint the halo below all markers so it does not hide nearby traffic.
    if let Some(selected) = selected_aircraft
        .and_then(|id| prepared.iter().find(|entry| &entry.aircraft_id == id))
    {
        let radius = selected.vertices[..selected.vertex_count]
            .iter()
            .map(|vertex| {
                let delta = *vertex - selected.center;
                f32::from(delta.x).hypot(delta.y.into())
            })
            .fold(0.0_f32, f32::max);
        let radius = px((radius + 5.0).max(14.0));
        window.paint_quad(
            fill(dot_bounds(selected.center, radius), gpui::rgba(0x71da_a166))
                .corner_radii(radius)
                .border_widths(px(1.5))
                .border_color(rgb(AIRCRAFT_SELECTED)),
        );
    }

    // 2. Paint aircraft silhouettes / zoomed-out pentagons on top of leader lines.
    layout.markers.reserve(prepared.len());
    for entry in prepared {
        paint_closed_polygon(
            &entry.vertices[..entry.vertex_count],
            entry.color,
            rgb(MAP),
            px(1.0),
            window,
        );
        layout.markers.push(traffic::RenderedAircraftMarker {
            aircraft_id: entry.aircraft_id.clone(),
            bounds: entry.silhouette_bounds,
            vertices: entry.vertices,
            vertex_count: entry.vertex_count,
        });
    }
}

pub(super) fn paint_closed_polygon(
    points: &[Point<Pixels>],
    fill_color: gpui::Rgba,
    stroke_color: gpui::Rgba,
    stroke_width: Pixels,
    window: &mut Window,
) {
    let Some((&first, rest)) = points.split_first() else {
        return;
    };
    let mut fill_path = PathBuilder::fill();
    fill_path.move_to(first);
    for &vertex in rest {
        fill_path.line_to(vertex);
    }
    fill_path.close();
    if let Ok(path) = fill_path.build() {
        window.paint_path(path, fill_color);
    }

    let mut stroke_path = PathBuilder::stroke(stroke_width);
    stroke_path.move_to(first);
    for &vertex in rest {
        stroke_path.line_to(vertex);
    }
    stroke_path.close();
    if let Ok(path) = stroke_path.build() {
        window.paint_path(path, stroke_color);
    }
}
