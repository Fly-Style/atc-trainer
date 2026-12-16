use super::aircraft::paint_closed_polygon;
use crate::{
    core::map::{airspace::own_ctr_boundaries, traffic::label_placement},
    sector::{Airport, Sector},
    ui::theme::{CTR_BOUNDARY, MAP, VFR_POINT},
};
use gpui::{
    fill, point, px, rgb, size, App, Bounds, PathBuilder, Pixels, Point, SharedString, TextRun,
    Window,
};

const VFR_MARKER_RADIUS: f32 = 5.0;

pub(super) fn paint_ctr_boundaries(
    sector: &Sector,
    airport: &Airport,
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    window: &mut Window,
) {
    let mut path = PathBuilder::stroke(px(1.2));
    for boundary in own_ctr_boundaries(sector, airport) {
        let mut vertices = boundary
            .vertices
            .iter()
            .map(|&[lon, lat]| project(airport.project_geo(lat, lon)));
        let Some(first) = vertices.next() else {
            continue;
        };
        path.move_to(first);
        for vertex in vertices {
            path.line_to(vertex);
        }
        if boundary.closed {
            path.line_to(first);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(CTR_BOUNDARY));
    }
}

pub(super) fn paint_vfr_points(
    airport: &Airport,
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    mut occupied: Vec<Bounds<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) {
    let font = window.text_style().font();
    let font_size = px(9.0);
    let height = font_size + px(4.0);
    let radius = px(VFR_MARKER_RADIUS);
    for vfr_point in &airport.vfr_points {
        let center = project(vfr_point.position);
        if !bounds.contains(&center) {
            continue;
        }
        let triangle = [
            center + point(px(0.0), -radius),
            center + point(radius, radius * 0.8),
            center + point(-radius, radius * 0.8),
        ];
        paint_closed_polygon(&triangle, rgb(VFR_POINT), rgb(MAP), px(1.0), window);

        let label = SharedString::from(vfr_point.name.clone());
        let run = TextRun {
            len: label.len(),
            font: font.clone(),
            color: rgb(VFR_POINT).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = window
            .text_system()
            .shape_line(label, font_size, &[run], None);
        let dimensions = size(text.width + px(6.0), height);
        let Some(label_bounds) =
            label_placement(center, dimensions, radius + px(2.0), bounds, &occupied)
        else {
            continue;
        };
        occupied.push(label_bounds);
        window.paint_quad(fill(label_bounds, gpui::rgba(0x0a0b_0bd0)));
        let _ = text.paint(
            label_bounds.origin + point(px(3.0), px(0.0)),
            height,
            window,
            cx,
        );
    }
}
