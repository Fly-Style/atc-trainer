use super::{
    geometry::coordinates,
    package::{PackageFiles, SectionItem},
    AirspaceBoundary, SectorError,
};

pub(super) fn load_airspace_boundaries(
    files: &mut PackageFiles,
    declarations: &[(usize, &str)],
) -> Result<Vec<AirspaceBoundary>, SectorError> {
    let mut boundaries = Vec::new();
    let mut current = None;
    files.visit_section_records(declarations, |item| match item {
        SectionItem::Record(row) => push_boundary_vertex(&mut boundaries, &mut current, row),
        SectionItem::Boundary => finish_boundary(&mut boundaries, current.take()),
    })?;
    finish_boundary(&mut boundaries, current);
    Ok(boundaries)
}

fn push_boundary_vertex(
    boundaries: &mut Vec<AirspaceBoundary>,
    current: &mut Option<AirspaceBoundary>,
    record: &str,
) {
    let mut fields = record.split(';').map(str::trim);
    let (Some(_tag), Some(name), Some(lat), Some(lon)) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return;
    };
    let Some(vertex) = coordinates(lat, lon).filter(|_| !name.is_empty()) else {
        return;
    };
    if let Some(boundary) = current
        .as_mut()
        .filter(|boundary| boundary.name.eq_ignore_ascii_case(name))
    {
        boundary.vertices.push(vertex);
        return;
    }
    finish_boundary(boundaries, current.take());
    *current = Some(AirspaceBoundary {
        name: name.to_owned(),
        vertices: vec![vertex],
        closed: false,
    });
}

fn finish_boundary(boundaries: &mut Vec<AirspaceBoundary>, boundary: Option<AirspaceBoundary>) {
    let Some(mut boundary) = boundary else {
        return;
    };
    if boundary.vertices.len() > 3 && boundary.vertices.first() == boundary.vertices.last() {
        boundary.vertices.pop();
        boundary.closed = true;
    }
    // FIR files can repeat a shared boundary, and a manifest can include a file twice.
    if boundary.vertices.len() < 2 || boundaries.contains(&boundary) {
        return;
    }
    boundary.vertices.shrink_to_fit();
    boundaries.push(boundary);
}
