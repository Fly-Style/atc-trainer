use atc_shared::aircraft::WakeTurbulenceCategory;

use crate::sector_camera::SectorTransform;

/// Minimum screen-space major extent (px) when zoomed out so small aircraft remain visible.
pub const MIN_SILHOUETTE_PX: f64 = 8.0;

/// Number of vertices in a closed top-down aircraft silhouette polygon.
pub const SILHOUETTE_VERTEX_COUNT: usize = 20;

/// Real-world metric dimensions for rendering a top-down aircraft silhouette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AircraftDimensions {
    pub length_m: f64,
    pub wingspan_m: f64,
    pub is_prop: bool,
}

impl AircraftDimensions {
    #[must_use]
    pub const fn new(length_m: f64, wingspan_m: f64, is_prop: bool) -> Self {
        Self {
            length_m,
            wingspan_m,
            is_prop,
        }
    }

    #[must_use]
    pub const fn max_extent_m(self) -> f64 {
        if self.length_m >= self.wingspan_m {
            self.length_m
        } else {
            self.wingspan_m
        }
    }
}

/// Look up real-world metric dimensions for an ICAO aircraft type, falling back to its wake class.
#[must_use]
pub fn aircraft_dimensions(
    aircraft_type: &str,
    wake_turbulence: WakeTurbulenceCategory,
) -> AircraftDimensions {
    let trimmed = aircraft_type.trim().as_bytes();
    if trimmed.len() == 4 {
        let code = [
            trimmed[0].to_ascii_uppercase(),
            trimmed[1].to_ascii_uppercase(),
            trimmed[2].to_ascii_uppercase(),
            trimmed[3].to_ascii_uppercase(),
        ];
        match &code {
            b"B738" | b"B737" | b"B38M" => return AircraftDimensions::new(39.5, 35.8, false),
            b"A320" | b"A20N" => return AircraftDimensions::new(37.6, 35.8, false),
            b"A319" => return AircraftDimensions::new(33.8, 35.8, false),
            b"A321" => return AircraftDimensions::new(44.5, 35.8, false),
            b"B77W" => return AircraftDimensions::new(73.9, 64.8, false),
            b"B744" | b"B748" => return AircraftDimensions::new(70.7, 64.4, false),
            b"A332" | b"A333" => return AircraftDimensions::new(63.7, 60.3, false),
            b"C172" => return AircraftDimensions::new(8.3, 11.0, true),
            _ => {}
        }
    }
    wake_category_dimensions(wake_turbulence)
}

#[must_use]
pub const fn wake_category_dimensions(
    wake_turbulence: WakeTurbulenceCategory,
) -> AircraftDimensions {
    match wake_turbulence {
        WakeTurbulenceCategory::Light => AircraftDimensions::new(10.0, 12.0, true),
        WakeTurbulenceCategory::Medium => AircraftDimensions::new(38.0, 35.8, false),
        WakeTurbulenceCategory::Heavy => AircraftDimensions::new(65.0, 62.0, false),
        WakeTurbulenceCategory::Super => AircraftDimensions::new(72.7, 79.8, false),
    }
}

/// Uniform scale factor applied in world metres so the silhouette stays at least `MIN_SILHOUETTE_PX`
/// when zoomed far out, and 1.0 (exact metric scale) otherwise.
#[must_use]
pub fn metric_scale_factor(dimensions: AircraftDimensions, pixels_per_meter: f64) -> f64 {
    if !pixels_per_meter.is_finite() || pixels_per_meter <= 0.0 {
        return 1.0;
    }
    let natural_px = dimensions.max_extent_m() * pixels_per_meter;
    if natural_px < MIN_SILHOUETTE_PX {
        MIN_SILHOUETTE_PX / natural_px
    } else {
        1.0
    }
}

// Starboard half-contours in normalized aircraft body coordinates `(right_frac, forward_frac)`:
// `forward` spans `[-0.5, +0.5]` (tail to nose) and `right` spans `[0.0, +0.5]` (centerline to tip).
// Mirroring the 9 interior points across `right = 0` produces a symmetric 20-vertex closed polygon.
const JET_STARBOARD_HALF: [[f64; 2]; 11] = [
    [0.0, 0.50],    // nose tip
    [0.048, 0.41],  // cockpit shoulder
    [0.058, 0.16],  // wing root leading edge
    [0.50, -0.06],  // swept wingtip leading edge
    [0.50, -0.14],  // swept wingtip trailing edge
    [0.058, -0.05], // wing root trailing edge
    [0.042, -0.34], // tailplane root leading edge
    [0.19, -0.44],  // tailplane tip leading edge
    [0.19, -0.49],  // tailplane tip trailing edge
    [0.025, -0.45], // tailplane root trailing edge
    [0.0, -0.50],   // tail cone tip
];

const PROP_STARBOARD_HALF: [[f64; 2]; 11] = [
    [0.0, 0.50],    // spinner tip
    [0.055, 0.42],  // cowling shoulder
    [0.065, 0.22],  // wing root leading edge
    [0.50, 0.20],   // straight wingtip leading edge
    [0.50, 0.03],   // straight wingtip trailing edge
    [0.065, 0.02],  // wing root trailing edge
    [0.035, -0.34], // tailplane root leading edge
    [0.18, -0.36],  // tailplane tip leading edge
    [0.18, -0.47],  // tailplane tip trailing edge
    [0.025, -0.47], // tailplane root trailing edge
    [0.0, -0.50],   // tail tip
];

/// Generate the aircraft's top-down polygon in local airport `[east, north]` metres, rotated
/// clockwise from true north by `heading_deg`.
#[must_use]
pub fn silhouette_world_polygon(
    center_m: [f64; 2],
    heading_deg: f64,
    dimensions: AircraftDimensions,
    scale: f64,
) -> [[f64; 2]; SILHOUETTE_VERTEX_COUNT] {
    let half = if dimensions.is_prop {
        &PROP_STARBOARD_HALF
    } else {
        &JET_STARBOARD_HALF
    };
    let heading_rad = if heading_deg.is_finite() {
        heading_deg.to_radians()
    } else {
        0.0
    };
    let (sin_h, cos_h) = heading_rad.sin_cos();
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let span = dimensions.wingspan_m * scale;
    let length = dimensions.length_m * scale;

    let transform_point = |right_frac: f64, forward_frac: f64| -> [f64; 2] {
        let right = right_frac * span;
        let forward = forward_frac * length;
        [
            center_m[0] + right * cos_h + forward * sin_h,
            center_m[1] - right * sin_h + forward * cos_h,
        ]
    };

    let mut polygon = [[0.0; 2]; SILHOUETTE_VERTEX_COUNT];
    for (index, &[right, forward]) in half.iter().enumerate() {
        polygon[index] = transform_point(right, forward);
    }
    // Mirror interior starboard vertices (indices 9 down to 1) to form the port side.
    for offset in 0..9 {
        let [right, forward] = half[9 - offset];
        polygon[11 + offset] = transform_point(-right, forward);
    }
    polygon
}

/// Project an aircraft's top-down silhouette directly in metres through `SectorTransform`,
/// applying the `MIN_SILHOUETTE_PX` zoomed-out readability floor when needed.
#[must_use]
pub(crate) fn project_silhouette(
    center_m: [f64; 2],
    heading_deg: f64,
    dimensions: AircraftDimensions,
    transform: SectorTransform,
) -> [[f64; 2]; SILHOUETTE_VERTEX_COUNT] {
    let scale = metric_scale_factor(dimensions, transform.pixels_per_meter());
    let world = silhouette_world_polygon(center_m, heading_deg, dimensions, scale);
    world.map(|point| transform.project(point))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sector_camera::{MapBounds, SectorCamera};

    fn extent(points: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
        let mut min = points[0];
        let mut max = points[0];
        for &[x, y] in &points[1..] {
            min[0] = min[0].min(x);
            min[1] = min[1].min(y);
            max[0] = max[0].max(x);
            max[1] = max[1].max(y);
        }
        (min, max)
    }

    #[test]
    fn looks_up_exact_metric_dimensions_for_known_icao_types() {
        let cases = [
            ("B738", WakeTurbulenceCategory::Medium, 39.5, 35.8, false),
            ("b737", WakeTurbulenceCategory::Medium, 39.5, 35.8, false),
            (" B38M ", WakeTurbulenceCategory::Medium, 39.5, 35.8, false),
            ("A320", WakeTurbulenceCategory::Medium, 37.6, 35.8, false),
            ("A20N", WakeTurbulenceCategory::Medium, 37.6, 35.8, false),
            ("A319", WakeTurbulenceCategory::Medium, 33.8, 35.8, false),
            ("A321", WakeTurbulenceCategory::Medium, 44.5, 35.8, false),
            ("B77W", WakeTurbulenceCategory::Heavy, 73.9, 64.8, false),
            ("B744", WakeTurbulenceCategory::Heavy, 70.7, 64.4, false),
            ("B748", WakeTurbulenceCategory::Heavy, 70.7, 64.4, false),
            ("A332", WakeTurbulenceCategory::Heavy, 63.7, 60.3, false),
            ("A333", WakeTurbulenceCategory::Heavy, 63.7, 60.3, false),
            ("C172", WakeTurbulenceCategory::Light, 8.3, 11.0, true),
        ];
        for (icao, wake, length_m, wingspan_m, is_prop) in cases {
            assert_eq!(
                aircraft_dimensions(icao, wake),
                AircraftDimensions::new(length_m, wingspan_m, is_prop),
                "dimensions mismatch for {icao}"
            );
        }
    }

    #[test]
    fn falls_back_to_wake_turbulence_category_for_unlisted_types() {
        assert_eq!(
            aircraft_dimensions("PA28", WakeTurbulenceCategory::Light),
            AircraftDimensions::new(10.0, 12.0, true)
        );
        assert_eq!(
            aircraft_dimensions("E190", WakeTurbulenceCategory::Medium),
            AircraftDimensions::new(38.0, 35.8, false)
        );
        assert_eq!(
            aircraft_dimensions("B789", WakeTurbulenceCategory::Heavy),
            AircraftDimensions::new(65.0, 62.0, false)
        );
        assert_eq!(
            aircraft_dimensions("A388", WakeTurbulenceCategory::Super),
            AircraftDimensions::new(72.7, 79.8, false)
        );
    }

    #[test]
    fn rotates_silhouette_clockwise_from_true_north_at_cardinal_headings() {
        let dims = aircraft_dimensions("B738", WakeTurbulenceCategory::Medium);
        let half_len = dims.length_m / 2.0;
        let half_span = dims.wingspan_m / 2.0;

        // Index 0 is the nose tip, index 10 is the tail tip, index 3 is the starboard wingtip.
        let cases = [
            (
                0.0,
                [0.0, half_len],
                [0.0, -half_len],
                [half_span, -0.06 * dims.length_m],
            ),
            (
                90.0,
                [half_len, 0.0],
                [-half_len, 0.0],
                [-0.06 * dims.length_m, -half_span],
            ),
            (
                180.0,
                [0.0, -half_len],
                [0.0, half_len],
                [-half_span, 0.06 * dims.length_m],
            ),
            (
                270.0,
                [-half_len, 0.0],
                [half_len, 0.0],
                [0.06 * dims.length_m, half_span],
            ),
        ];
        for (heading, expected_nose, expected_tail, expected_starboard_wing) in cases {
            let poly = silhouette_world_polygon([0.0, 0.0], heading, dims, 1.0);
            let nose = poly[0];
            let tail = poly[10];
            let starboard = poly[3];
            assert!(
                (nose[0] - expected_nose[0]).abs() < 1e-9
                    && (nose[1] - expected_nose[1]).abs() < 1e-9,
                "heading {heading}: nose {nose:?} != {expected_nose:?}"
            );
            assert!(
                (tail[0] - expected_tail[0]).abs() < 1e-9
                    && (tail[1] - expected_tail[1]).abs() < 1e-9,
                "heading {heading}: tail {tail:?} != {expected_tail:?}"
            );
            assert!(
                (starboard[0] - expected_starboard_wing[0]).abs() < 1e-9
                    && (starboard[1] - expected_starboard_wing[1]).abs() < 1e-9,
                "heading {heading}: starboard wing {starboard:?} != {expected_starboard_wing:?}"
            );
        }
    }

    #[test]
    fn enforces_eight_pixel_floor_when_zoomed_out_and_exact_metric_scale_when_zoomed_in() {
        let c172 = aircraft_dimensions("C172", WakeTurbulenceCategory::Light);
        let b77w = aircraft_dimensions("B77W", WakeTurbulenceCategory::Heavy);

        // Full-airport overview: 4000 m across 800 px (~0.176 px/m).
        let overview_bounds =
            MapBounds::from_points([[-2000.0, -2000.0], [2000.0, 2000.0]]).unwrap();
        let overview = SectorCamera::default().layout(overview_bounds, [800.0, 800.0]);

        let c172_overview = project_silhouette([0.0, 0.0], 0.0, c172, overview);
        let (min, max) = extent(&c172_overview);
        let c172_w = max[0] - min[0];
        let c172_h = max[1] - min[1];
        assert!(
            (c172_w - MIN_SILHOUETTE_PX).abs() < 1e-6,
            "C172 wingspan should clamp to 8 px floor, got {c172_w}"
        );
        assert!(
            (c172_h / c172_w - c172.length_m / c172.wingspan_m).abs() < 1e-6,
            "8 px floor must preserve aspect ratio"
        );

        let b77w_overview = project_silhouette([0.0, 0.0], 0.0, b77w, overview);
        let (min, max) = extent(&b77w_overview);
        let expected_b77w_h = b77w.length_m * overview.pixels_per_meter();
        let expected_b77w_w = b77w.wingspan_m * overview.pixels_per_meter();
        assert!(expected_b77w_h > MIN_SILHOUETTE_PX);
        assert!((max[1] - min[1] - expected_b77w_h).abs() < 1e-6);
        assert!((max[0] - min[0] - expected_b77w_w).abs() < 1e-6);

        // Apron zoom: 200 m across 800 px (~3.52 px/m), even C172 is exact metric scale.
        let apron_bounds = MapBounds::from_points([[-100.0, -100.0], [100.0, 100.0]]).unwrap();
        let apron = SectorCamera::default().layout(apron_bounds, [800.0, 800.0]);
        let c172_apron = project_silhouette([0.0, 0.0], 90.0, c172, apron);
        let (min, max) = extent(&c172_apron);
        assert!((max[0] - min[0] - c172.length_m * apron.pixels_per_meter()).abs() < 1e-6);
        assert!((max[1] - min[1] - c172.wingspan_m * apron.pixels_per_meter()).abs() < 1e-6);
    }

    #[test]
    fn screen_projection_points_nose_up_at_zero_and_right_at_ninety() {
        let b738 = aircraft_dimensions("B738", WakeTurbulenceCategory::Medium);
        let bounds = MapBounds::from_points([[-100.0, -100.0], [100.0, 100.0]]).unwrap();
        let transform = SectorCamera::default().layout(bounds, [400.0, 400.0]);
        let center = transform.project([0.0, 0.0]);

        let north = project_silhouette([0.0, 0.0], 0.0, b738, transform);
        assert!(
            north[0][1] < center[1],
            "heading 0° nose should point up (-y)"
        );
        assert!((north[0][0] - center[0]).abs() < 1e-6);

        let east = project_silhouette([0.0, 0.0], 90.0, b738, transform);
        assert!(
            east[0][0] > center[0],
            "heading 90° nose should point right (+x)"
        );
        assert!((east[0][1] - center[1]).abs() < 1e-6);
    }
}
