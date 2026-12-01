//! Metric-scale top-down silhouette rendering for [`AircraftModel`].
//!
//! Specializes [`AircraftSilhouette`] for the domain's [`AircraftModel`] enum, pairing each
//! aircraft with a compile-time mirrored normalized contour, clockwise true-north rotation,
//! and camera projection with a [`MIN_SILHOUETTE_PX`] zoomed-out readability floor.

use atc_shared::aircraft::AircraftModel;

use crate::sector_camera::SectorTransform;

/// Minimum screen-space major extent (px) when zoomed out so small aircraft remain visible.
pub const MIN_SILHOUETTE_PX: f64 = 8.0;

const HALF_VERTEX_COUNT: usize = 11;

/// Number of vertices in a closed top-down aircraft silhouette polygon.
pub const SILHOUETTE_VERTEX_COUNT: usize = (HALF_VERTEX_COUNT - 1) * 2;

/// Specialized top-down silhouette geometry for a supported aircraft model.
pub trait AircraftSilhouette: Copy {
    /// Closed normalized contour (`[right_frac, forward_frac]`) in aircraft body coordinates.
    #[must_use]
    fn contour(self) -> &'static [[f64; 2]; SILHOUETTE_VERTEX_COUNT];

    /// Uniform world-space scale multiplier that enforces [`MIN_SILHOUETTE_PX`] when zoomed out
    /// and returns `1.0` (exact metric scale) otherwise.
    #[must_use]
    fn scale_for_zoom(self, pixels_per_meter: f64) -> f64;

    /// Build the closed top-down polygon in local airport `[east, north]` metres, rotated
    /// clockwise from true north by `heading_deg`.
    #[must_use]
    fn world_polygon(
        self,
        center_m: [f64; 2],
        heading_deg: f64,
        scale: f64,
    ) -> [[f64; 2]; SILHOUETTE_VERTEX_COUNT];
}

impl AircraftSilhouette for AircraftModel {
    fn contour(self) -> &'static [[f64; 2]; SILHOUETTE_VERTEX_COUNT] {
        match self {
            Self::C172 => &PROP_CONTOUR,
            Self::B737 | Self::A320 | Self::B77W => &JET_CONTOUR,
        }
    }

    fn scale_for_zoom(self, pixels_per_meter: f64) -> f64 {
        if !pixels_per_meter.is_finite() || pixels_per_meter <= 0.0 {
            return 1.0;
        }
        let natural_px = self.dimensions().max_extent_m() * pixels_per_meter;
        if natural_px < MIN_SILHOUETTE_PX {
            MIN_SILHOUETTE_PX / natural_px
        } else {
            1.0
        }
    }

    fn world_polygon(
        self,
        center_m: [f64; 2],
        heading_deg: f64,
        scale: f64,
    ) -> [[f64; 2]; SILHOUETTE_VERTEX_COUNT] {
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
        let dims = self.dimensions();
        let span = dims.wingspan_m * scale;
        let length = dims.length_m * scale;

        self.contour().map(|[right_frac, forward_frac]| {
            let right = right_frac * span;
            let forward = forward_frac * length;
            [
                center_m[0] + right * cos_h + forward * sin_h,
                center_m[1] - right * sin_h + forward * cos_h,
            ]
        })
    }
}

/// Project an aircraft's silhouette directly in metres through `transform`, applying the
/// zoomed-out readability floor when needed.
#[must_use]
pub(crate) fn project(
    model: impl AircraftSilhouette,
    center_m: [f64; 2],
    heading_deg: f64,
    transform: SectorTransform,
) -> [[f64; 2]; SILHOUETTE_VERTEX_COUNT] {
    let scale = model.scale_for_zoom(transform.pixels_per_meter());
    model
        .world_polygon(center_m, heading_deg, scale)
        .map(|vertex| transform.project(vertex))
}

/// Mirrors a nose-to-tail starboard half-contour (`[right_frac, forward_frac]`) across the
/// centerline at compile time into a symmetric closed polygon.
const fn mirror_starboard_contour(
    half: &[[f64; 2]; HALF_VERTEX_COUNT],
) -> [[f64; 2]; SILHOUETTE_VERTEX_COUNT] {
    let mut polygon = [[0.0; 2]; SILHOUETTE_VERTEX_COUNT];
    let mut i = 0;
    while i < HALF_VERTEX_COUNT {
        polygon[i] = half[i];
        i += 1;
    }
    let interior_count = HALF_VERTEX_COUNT - 2;
    let mut port = 0;
    while port < interior_count {
        let [right, forward] = half[interior_count - port];
        polygon[HALF_VERTEX_COUNT + port] = [-right, forward];
        port += 1;
    }
    polygon
}

const JET_CONTOUR: [[f64; 2]; SILHOUETTE_VERTEX_COUNT] = mirror_starboard_contour(&[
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
]);

const PROP_CONTOUR: [[f64; 2]; SILHOUETTE_VERTEX_COUNT] = mirror_starboard_contour(&[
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
]);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sector_camera::{MapBounds, SectorCamera};

    fn bounding_size(points: &[[f64; 2]]) -> [f64; 2] {
        let mut min = points[0];
        let mut max = points[0];
        for &[x, y] in &points[1..] {
            min[0] = min[0].min(x);
            min[1] = min[1].min(y);
            max[0] = max[0].max(x);
            max[1] = max[1].max(y);
        }
        [max[0] - min[0], max[1] - min[1]]
    }

    #[test]
    fn rotates_world_polygon_clockwise_from_true_north_at_cardinal_headings() {
        let model = AircraftModel::B737;
        let dims = model.dimensions();
        let half_len = dims.length_m / 2.0;

        let cases = [
            (0.0, [0.0, half_len], [dims.wingspan_m, dims.length_m]),
            (90.0, [half_len, 0.0], [dims.length_m, dims.wingspan_m]),
            (180.0, [0.0, -half_len], [dims.wingspan_m, dims.length_m]),
            (270.0, [-half_len, 0.0], [dims.length_m, dims.wingspan_m]),
        ];
        for (heading, expected_nose, expected_extent) in cases {
            let poly = model.world_polygon([0.0, 0.0], heading, 1.0);
            let nose = poly[0];
            assert!(
                (nose[0] - expected_nose[0]).abs() < 1e-9
                    && (nose[1] - expected_nose[1]).abs() < 1e-9,
                "heading {heading}: nose {nose:?} != {expected_nose:?}"
            );
            let [width, height] = bounding_size(&poly);
            assert!(
                (width - expected_extent[0]).abs() < 1e-9
                    && (height - expected_extent[1]).abs() < 1e-9,
                "heading {heading}: extent [{width}, {height}] != {expected_extent:?}"
            );
        }
    }

    #[test]
    fn enforces_eight_pixel_floor_uniformly_when_zoomed_out() {
        let c172 = AircraftModel::C172;
        let dims = c172.dimensions();
        let overview_bounds =
            MapBounds::from_points([[-2000.0, -2000.0], [2000.0, 2000.0]]).unwrap();
        let overview = SectorCamera::default().layout(overview_bounds, [800.0, 800.0]);

        let [width, height] = bounding_size(&project(c172, [0.0, 0.0], 0.0, overview));
        assert!(
            (width - MIN_SILHOUETTE_PX).abs() < 1e-6,
            "C172 wingspan should clamp to 8 px floor, got {width}"
        );
        assert!(
            (height / width - dims.length_m / dims.wingspan_m).abs() < 1e-6,
            "8 px floor must preserve aspect ratio"
        );
    }

    #[test]
    fn preserves_exact_metric_scale_above_the_eight_pixel_floor() {
        let overview_bounds =
            MapBounds::from_points([[-2000.0, -2000.0], [2000.0, 2000.0]]).unwrap();
        let overview = SectorCamera::default().layout(overview_bounds, [800.0, 800.0]);
        let b77w = AircraftModel::B77W;
        let [w, h] = bounding_size(&project(b77w, [0.0, 0.0], 0.0, overview));
        assert!((h - b77w.dimensions().length_m * overview.pixels_per_meter()).abs() < 1e-6);
        assert!((w - b77w.dimensions().wingspan_m * overview.pixels_per_meter()).abs() < 1e-6);

        let apron_bounds = MapBounds::from_points([[-100.0, -100.0], [100.0, 100.0]]).unwrap();
        let apron = SectorCamera::default().layout(apron_bounds, [800.0, 800.0]);
        let c172 = AircraftModel::C172;
        let [w, h] = bounding_size(&project(c172, [0.0, 0.0], 90.0, apron));
        assert!((w - c172.dimensions().length_m * apron.pixels_per_meter()).abs() < 1e-6);
        assert!((h - c172.dimensions().wingspan_m * apron.pixels_per_meter()).abs() < 1e-6);
    }

    #[test]
    fn projects_heading_zero_upward_and_heading_ninety_rightward() {
        let bounds = MapBounds::from_points([[-100.0, -100.0], [100.0, 100.0]]).unwrap();
        let transform = SectorCamera::default().layout(bounds, [400.0, 400.0]);
        let center = transform.project([0.0, 0.0]);

        let north = project(AircraftModel::B737, [0.0, 0.0], 0.0, transform);
        assert!(
            north[0][1] < center[1],
            "heading 0° nose should point up (-y)"
        );
        assert!((north[0][0] - center[0]).abs() < 1e-6);

        let east = project(AircraftModel::B737, [0.0, 0.0], 90.0, transform);
        assert!(
            east[0][0] > center[0],
            "heading 90° nose should point right (+x)"
        );
        assert!((east[0][1] - center[1]).abs() < 1e-6);
    }

    #[test]
    fn guards_non_finite_inputs_without_producing_nan_vertices() {
        let model = AircraftModel::A320;
        assert_eq!(model.scale_for_zoom(f64::NAN), 1.0);
        assert_eq!(model.scale_for_zoom(0.0), 1.0);
        let poly = model.world_polygon([10.0, 20.0], f64::NAN, f64::INFINITY);
        assert!(poly.iter().all(|[x, y]| x.is_finite() && y.is_finite()));
    }
}
