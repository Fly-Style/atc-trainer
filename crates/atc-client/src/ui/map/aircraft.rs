use crate::core::{
    camera::{pixel_point, project_map_point, SectorTransform},
    silhouettes,
    traffic::{self, dot_bounds, polygon_bounds},
};
use crate::ui::theme::{AIRCRAFT_SELECTED, BORDER, MAP, TEXT};
use atc_shared::ids::AircraftId;
use gpui::{
    fill, point, px, rgb, size, App, Bounds, PathBuilder, Pixels, Point, Size, TextRun, Window,
};
struct PreparedAircraft<'a> {
    item: traffic::TrafficRenderItem<'a>,
    center: Point<Pixels>,
    vertices: [Point<Pixels>; silhouettes::SILHOUETTE_VERTEX_COUNT],
    vertex_count: usize,
    silhouette_bounds: Bounds<Pixels>,
    color: gpui::Rgba,
    top: gpui::ShapedLine,
    bottom: Option<gpui::ShapedLine>,
    dimensions: Size<Pixels>,
    label: Option<Bounds<Pixels>>,
}

fn prepare_aircraft<'a>(
    traffic: impl Iterator<Item = traffic::TrafficRenderItem<'a>>,
    transform: SectorTransform,
    bounds: Bounds<Pixels>,
    window: &Window,
) -> Vec<PreparedAircraft<'a>> {
    let font = window.text_style().font();
    let shape = |text: String, font_size: Pixels, text_color: gpui::Rgba| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: text_color.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text.into(), font_size, &[run], None)
    };

    traffic
        .filter_map(|item| {
            let projected = silhouettes::project(
                item.aircraft_model(),
                item.position_m,
                item.heading_deg(),
                transform,
            );
            let mut vertices = [Point::default(); silhouettes::SILHOUETTE_VERTEX_COUNT];
            let projected_vertices = projected.vertices();
            let vertex_count = projected_vertices.len();
            for (slot, &vertex) in vertices.iter_mut().zip(projected_vertices) {
                *slot = pixel_point(bounds.origin, vertex);
            }
            let silhouette_bounds = polygon_bounds(&vertices[..vertex_count], px(1.0));
            if !bounds.intersects(&silhouette_bounds) {
                return None;
            }
            let center = project_map_point(transform, bounds.origin, item.position_m);
            let color = rgb(item.accent_rgb);
            let (first_line, second_line) = item.label_lines();
            let top = shape(first_line, px(traffic::LABEL_PRIMARY_FONT_PX), color);
            let bottom = (!second_line.is_empty())
                .then(|| shape(second_line, px(traffic::LABEL_SECONDARY_FONT_PX), rgb(TEXT)));
            let text_width = bottom
                .as_ref()
                .map_or(top.width, |line| top.width.max(line.width));
            let dimensions = traffic::label_box_dimensions(text_width, bottom.is_some());
            Some(PreparedAircraft {
                item,
                center,
                vertices,
                vertex_count,
                silhouette_bounds,
                color,
                top,
                bottom,
                dimensions,
                label: None,
            })
        })
        .collect()
}

pub(super) fn paint_aircraft<'a>(
    traffic: impl Iterator<Item = traffic::TrafficRenderItem<'a>>,
    layout: &mut traffic::TrafficLayout,
    selected_aircraft: Option<&AircraftId>,
    transform: SectorTransform,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut prepared = prepare_aircraft(traffic, transform, bounds, window);
    if prepared.is_empty() {
        return;
    }

    let mut occupied = Vec::with_capacity(prepared.len() * 2);
    occupied.extend(prepared.iter().map(|entry| entry.silhouette_bounds));

    // Place user-positioned labels first so auto-placed labels stay clear of them.
    if !layout.label_offsets.is_empty() {
        for entry in &mut prepared {
            if let Some(offset) = layout.label_offsets.get(entry.item.aircraft_id()) {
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

    paint_markers(&prepared, selected_aircraft, layout, window);

    // 3. Paint aircraft labels on top and record hit areas in paint order.
    let primary_line_height = px(traffic::LABEL_PRIMARY_LINE_HEIGHT_PX);
    let secondary_line_height = px(traffic::LABEL_SECONDARY_LINE_HEIGHT_PX);
    let secondary_y_offset = px(traffic::LABEL_PRIMARY_LINE_HEIGHT_PX + traffic::LABEL_LINE_GAP_PX);
    layout.labels.reserve(prepared.len());
    for entry in prepared {
        let Some(label) = entry.label else {
            continue;
        };
        window.paint_quad(
            fill(label, gpui::rgba(0x171a_1bf2))
                .border_widths(px(1.0))
                .border_color(rgb(BORDER)),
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
        let text_origin = label.origin
            + point(
                px(traffic::LABEL_TEXT_LEFT_INSET_PX),
                px(traffic::LABEL_TEXT_VERTICAL_PAD_PX),
            );
        let _ = entry
            .top
            .paint(text_origin, primary_line_height, window, cx);
        if let Some(bottom) = entry.bottom {
            let _ = bottom.paint(
                text_origin + point(px(0.0), secondary_y_offset),
                secondary_line_height,
                window,
                cx,
            );
        }
        layout.labels.push(traffic::RenderedAircraftLabel {
            aircraft_id: entry.item.aircraft_id().clone(),
            aircraft_center: entry.center,
            bounds: label,
        });
    }
}

fn paint_markers(
    prepared: &[PreparedAircraft<'_>],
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

    // Paint the halo below all markers so it does not hide nearby traffic.
    if let Some(selected) = selected_aircraft
        .and_then(|id| prepared.iter().find(|entry| entry.item.aircraft_id() == id))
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
            aircraft_id: entry.item.aircraft_id().clone(),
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
