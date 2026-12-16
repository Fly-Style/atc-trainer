use super::Airport;

pub(super) const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;

pub(super) fn scale_x(origin_lat_deg: f64) -> f64 {
    METRES_PER_DEGREE * origin_lat_deg.to_radians().cos()
}

pub(super) fn project_position([lon, lat]: [f64; 2], scale_x: f64, [x, y]: [f64; 2]) -> [f64; 2] {
    // shortcut: local metric projection at airport scale, use a regional projection for wider charts.
    let longitude_delta = (x - lon + 180.0).rem_euclid(360.0) - 180.0;
    [longitude_delta * scale_x, (y - lat) * METRES_PER_DEGREE]
}

/// Converts the center of the projected linework back to degrees, so that the
/// bounding box stays correct for an airport across the anti-meridian.
pub(super) fn linework_center(airport: &Airport) -> [f64; 2] {
    let mut points = airport.lines.iter().flat_map(|line| [line.start, line.end]);
    let Some(first) = points.next() else {
        return airport.origin_lon_lat;
    };
    let (min, max) = points.fold((first, first), |(min, max), [x, y]| {
        ([min[0].min(x), min[1].min(y)], [max[0].max(x), max[1].max(y)])
    });
    let [lon, lat] = airport.origin_lon_lat;
    [
        (lon + min[0].midpoint(max[0]) / airport.scale_x + 180.0).rem_euclid(360.0) - 180.0,
        lat + min[1].midpoint(max[1]) / METRES_PER_DEGREE,
    ]
}

pub(super) fn project(airport: &mut Airport) {
    let origin = airport.origin_lon_lat;
    let scale_x = airport.scale_x;
    let project = |position| project_position(origin, scale_x, position);
    for line in &mut airport.lines {
        line.start = project(line.start);
        line.end = project(line.end);
    }
    for fill in &mut airport.fills {
        for point in &mut fill.vertices {
            *point = project(*point);
        }
    }
    for label in &mut airport.labels {
        label.position = project(label.position);
    }
    for stand in &mut airport.stands {
        stand.position = project(stand.position);
    }
    for point in &mut airport.vfr_points {
        point.position = project(point.position);
    }
    for threshold in &mut airport.runway_thresholds {
        threshold.position = project(threshold.position);
        threshold.reciprocal_position = project(threshold.reciprocal_position);
    }
    if let Ok(anchors) = &mut airport.anchors {
        for anchor in anchors {
            anchor.position = project(anchor.position);
        }
    }
}
