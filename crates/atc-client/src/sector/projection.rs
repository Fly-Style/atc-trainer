use atc_shared::geo::{wrap_longitude, METRES_PER_DEGREE};

use super::Line;

/// Local metric projection anchored at an airport's first linework vertex.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirportProjection {
    /// Projection reference `[lon_deg, lat_deg]` from the airport's first line segment.
    pub origin_lon_lat: [f64; 2],
    scale_x: f64,
}

impl AirportProjection {
    #[must_use]
    pub fn from_origin(origin_lon_lat: [f64; 2]) -> Self {
        Self {
            origin_lon_lat,
            scale_x: METRES_PER_DEGREE * origin_lon_lat[1].to_radians().cos(),
        }
    }

    /// Projects `[lon_deg, lat_deg]` into local `[east_m, north_m]` offsets.
    #[must_use]
    pub fn project(&self, [lon_deg, lat_deg]: [f64; 2]) -> [f64; 2] {
        // shortcut: local metric projection at airport scale, use a regional projection for wider charts.
        let [origin_lon, origin_lat] = self.origin_lon_lat;
        let longitude_delta = wrap_longitude(lon_deg - origin_lon);
        [
            longitude_delta * self.scale_x,
            (lat_deg - origin_lat) * METRES_PER_DEGREE,
        ]
    }

    /// Projects `(lat_deg, lon_deg)` into local `[east_m, north_m]` offsets.
    #[must_use]
    pub fn project_lat_lon(&self, lat_deg: f64, lon_deg: f64) -> [f64; 2] {
        self.project([lon_deg, lat_deg])
    }

    /// Converts the center of projected linework back to degrees so the
    /// bounding box stays correct for an airport across the anti-meridian.
    #[must_use]
    pub fn linework_center(&self, lines: &[Line]) -> [f64; 2] {
        let mut points = lines.iter().flat_map(|line| [line.start, line.end]);
        let Some(first) = points.next() else {
            return self.origin_lon_lat;
        };
        let (min, max) = points.fold((first, first), |(min, max), [x, y]| {
            ([min[0].min(x), min[1].min(y)], [max[0].max(x), max[1].max(y)])
        });
        let [lon, lat] = self.origin_lon_lat;
        [
            wrap_longitude(lon + min[0].midpoint(max[0]) / self.scale_x),
            lat + min[1].midpoint(max[1]) / METRES_PER_DEGREE,
        ]
    }
}
