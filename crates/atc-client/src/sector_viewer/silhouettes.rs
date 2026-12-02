//! Metric-scale top-down silhouette rendering and zoomed-out directional pentagon fallback for
//! [`AircraftModel`].
//!
//! Above [`SILHOUETTE_BREAKPOINT_PX`], aircraft render as exact metric-scale 20-vertex top-down
//! silhouettes rotated clockwise from true north. Once zoomed out past the readability breakpoint,
//! they switch to a non-scalable screen-space directional pentagon (square body with its nose edge
//! replaced by a pointed `^` apex) sized by wake category (`L`, `M`, `H`/`J`) and rotated along
//! `heading_deg`.

use atc_shared::aircraft::{AircraftModel, WakeTurbulenceCategory};

use crate::sector_camera::SectorTransform;

/// Minimum natural screen-space major extent (px) required to render the detailed metric
/// silhouette; below this breakpoint, aircraft render as a fixed-size directional pentagon.
pub const SILHOUETTE_BREAKPOINT_PX: f64 = 24.0;

const HALF_VERTEX_COUNT: usize = 11;

/// Number of vertices in a closed top-down aircraft silhouette polygon.
pub const SILHOUETTE_VERTEX_COUNT: usize = (HALF_VERTEX_COUNT - 1) * 2;

/// Number of vertices in the zoomed-out directional pentagon marker.
pub const PENTAGON_VERTEX_COUNT: usize = 5;

/// Screen-space width and length (px) of the non-scalable Heavy (`H`/`J`) directional pentagon.
pub const PENTAGON_HEAVY_WIDTH_PX: f64 = 10.0;
pub const PENTAGON_HEAVY_LENGTH_PX: f64 = 12.0;

/// Screen-space width and length (px) of the non-scalable Medium (`M`) directional pentagon.
pub const PENTAGON_MEDIUM_WIDTH_PX: f64 = 8.0;
pub const PENTAGON_MEDIUM_LENGTH_PX: f64 = 10.0;

/// Screen-space width and length (px) of the non-scalable Light (`L`) directional pentagon.
pub const PENTAGON_LIGHT_WIDTH_PX: f64 = 6.0;
pub const PENTAGON_LIGHT_LENGTH_PX: f64 = 8.0;

/// Visual marker shape selected for an aircraft at the active camera zoom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    /// Exact metric-scale 20-vertex top-down aircraft silhouette.
    Silhouette,
    /// Fixed screen-size directional pentagon (square base + pointed `^` nose).
    Pentagon,
}

/// Stack-allocated projected screen-space polygon for a single aircraft.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedMarker {
    vertices: [[f64; 2]; SILHOUETTE_VERTEX_COUNT],
    len: usize,
    kind: MarkerKind,
}

impl ProjectedMarker {
    #[must_use]
    pub fn vertices(&self) -> &[[f64; 2]] {
        &self.vertices[..self.len]
    }

    #[must_use]
    pub const fn kind(&self) -> MarkerKind {
        self.kind
    }
}

/// Specialized top-down silhouette geometry for a supported aircraft model.
pub trait AircraftSilhouette: Copy {
    /// Closed normalized contour (`[right_frac, forward_frac]`) in aircraft body coordinates.
    #[must_use]
    fn contour(self) -> &'static [[f64; 2]; SILHOUETTE_VERTEX_COUNT];

    /// Fixed screen-space pentagon contour (`[right_px, forward_px]`) used below
    /// [`SILHOUETTE_BREAKPOINT_PX`], sized by aircraft wake category.
    #[must_use]
    fn pentagon_contour(self) -> &'static [[f64; 2]; PENTAGON_VERTEX_COUNT];

    /// Returns `true` when the aircraft's natural metric extent at `pixels_per_meter` is smaller
    /// than [`SILHOUETTE_BREAKPOINT_PX`] and should render as a fixed-size directional pentagon.
    #[must_use]
    fn uses_pentagon(self, pixels_per_meter: f64) -> bool;

    /// Build the closed exact-metric top-down polygon in local airport `[east, north]` metres,
    /// rotated clockwise from true north by `heading_deg`.
    #[must_use]
    fn world_polygon(
        self,
        center_m: [f64; 2],
        heading_deg: f64,
    ) -> [[f64; 2]; SILHOUETTE_VERTEX_COUNT];
}

impl AircraftSilhouette for AircraftModel {
    fn contour(self) -> &'static [[f64; 2]; SILHOUETTE_VERTEX_COUNT] {
        match self {
            Self::C172 => &PROP_CONTOUR,
            Self::B737 | Self::A320 | Self::B77W => &JET_CONTOUR,
        }
    }

    fn pentagon_contour(self) -> &'static [[f64; 2]; PENTAGON_VERTEX_COUNT] {
        match self.wake_category() {
            WakeTurbulenceCategory::Light => &LIGHT_PENTAGON_PX,
            WakeTurbulenceCategory::Medium => &MEDIUM_PENTAGON_PX,
            WakeTurbulenceCategory::Heavy | WakeTurbulenceCategory::Super => &HEAVY_PENTAGON_PX,
        }
    }

    fn uses_pentagon(self, pixels_per_meter: f64) -> bool {
        if !pixels_per_meter.is_finite() || pixels_per_meter <= 0.0 {
            return true;
        }
        self.dimensions().max_extent_m() * pixels_per_meter < SILHOUETTE_BREAKPOINT_PX
    }

    fn world_polygon(
        self,
        center_m: [f64; 2],
        heading_deg: f64,
    ) -> [[f64; 2]; SILHOUETTE_VERTEX_COUNT] {
        let (sin_h, cos_h) = heading_sin_cos(heading_deg);
        let dims = self.dimensions();

        self.contour().map(|[right_frac, forward_frac]| {
            let right = right_frac * dims.wingspan_m;
            let forward = forward_frac * dims.length_m;
            [
                center_m[0] + right * cos_h + forward * sin_h,
                center_m[1] - right * sin_h + forward * cos_h,
            ]
        })
    }
}

/// Project an aircraft through `transform`, returning an exact metric silhouette above
/// [`SILHOUETTE_BREAKPOINT_PX`] or a fixed-size directional pentagon below it.
#[must_use]
pub(crate) fn project(
    model: impl AircraftSilhouette,
    center_m: [f64; 2],
    heading_deg: f64,
    transform: SectorTransform,
) -> ProjectedMarker {
    if model.uses_pentagon(transform.pixels_per_meter()) {
        let center_px = transform.project(center_m);
        let pentagon = pentagon_screen_polygon(model, center_px, heading_deg);
        let mut vertices = [[0.0; 2]; SILHOUETTE_VERTEX_COUNT];
        vertices[..PENTAGON_VERTEX_COUNT].copy_from_slice(&pentagon);
        ProjectedMarker {
            vertices,
            len: PENTAGON_VERTEX_COUNT,
            kind: MarkerKind::Pentagon,
        }
    } else {
        let vertices = model
            .world_polygon(center_m, heading_deg)
            .map(|vertex| transform.project(vertex));
        ProjectedMarker {
            vertices,
            len: SILHOUETTE_VERTEX_COUNT,
            kind: MarkerKind::Silhouette,
        }
    }
}

/// Builds the non-scalable screen-space directional pentagon (`[x, y]` px, `+y` down) for `model`,
/// centered at `center_px` and rotated clockwise from true north (`-y`) by `heading_deg`.
#[must_use]
pub fn pentagon_screen_polygon(
    model: impl AircraftSilhouette,
    center_px: [f64; 2],
    heading_deg: f64,
) -> [[f64; 2]; PENTAGON_VERTEX_COUNT] {
    let (sin_h, cos_h) = heading_sin_cos(heading_deg);
    model.pentagon_contour().map(|[right_px, forward_px]| {
        [
            center_px[0] + right_px * cos_h + forward_px * sin_h,
            center_px[1] + right_px * sin_h - forward_px * cos_h,
        ]
    })
}

#[must_use]
fn heading_sin_cos(heading_deg: f64) -> (f64, f64) {
    let heading_rad = if heading_deg.is_finite() {
        heading_deg.to_radians()
    } else {
        0.0
    };
    heading_rad.sin_cos()
}

/// Builds a centered screen-space directional pentagon (`[right_px, forward_px]`): square body
/// with its forward edge replaced by a 45° `^` nose apex.
const fn pentagon_contour_for_size(
    width_px: f64,
    length_px: f64,
) -> [[f64; 2]; PENTAGON_VERTEX_COUNT] {
    let half_w = width_px / 2.0;
    let half_l = length_px / 2.0;
    let shoulder = half_l - half_w;
    [
        [0.0, half_l],       // nose apex (^)
        [half_w, shoulder],  // front-right shoulder
        [half_w, -half_l],   // rear-right corner
        [-half_w, -half_l],  // rear-left corner
        [-half_w, shoulder], // front-left shoulder
    ]
}

const HEAVY_PENTAGON_PX: [[f64; 2]; PENTAGON_VERTEX_COUNT] =
    pentagon_contour_for_size(PENTAGON_HEAVY_WIDTH_PX, PENTAGON_HEAVY_LENGTH_PX);
const MEDIUM_PENTAGON_PX: [[f64; 2]; PENTAGON_VERTEX_COUNT] =
    pentagon_contour_for_size(PENTAGON_MEDIUM_WIDTH_PX, PENTAGON_MEDIUM_LENGTH_PX);
const LIGHT_PENTAGON_PX: [[f64; 2]; PENTAGON_VERTEX_COUNT] =
    pentagon_contour_for_size(PENTAGON_LIGHT_WIDTH_PX, PENTAGON_LIGHT_LENGTH_PX);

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
            let poly = model.world_polygon([0.0, 0.0], heading);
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
    fn switches_to_category_sized_non_scalable_pentagon_below_breakpoint() {
        let overview_bounds =
            MapBounds::from_points([[-3000.0, -3000.0], [3000.0, 3000.0]]).unwrap();
        let overview = SectorCamera::default().layout(overview_bounds, [800.0, 800.0]);
        let medium_bounds = MapBounds::from_points([[-1500.0, -1500.0], [1500.0, 1500.0]]).unwrap();
        let medium = SectorCamera::default().layout(medium_bounds, [800.0, 800.0]);

        for (model, expected_w, expected_h) in [
            (
                AircraftModel::C172,
                PENTAGON_LIGHT_WIDTH_PX,
                PENTAGON_LIGHT_LENGTH_PX,
            ),
            (
                AircraftModel::A320,
                PENTAGON_MEDIUM_WIDTH_PX,
                PENTAGON_MEDIUM_LENGTH_PX,
            ),
            (
                AircraftModel::B737,
                PENTAGON_MEDIUM_WIDTH_PX,
                PENTAGON_MEDIUM_LENGTH_PX,
            ),
            (
                AircraftModel::B77W,
                PENTAGON_HEAVY_WIDTH_PX,
                PENTAGON_HEAVY_LENGTH_PX,
            ),
        ] {
            let far = project(model, [0.0, 0.0], 0.0, overview);
            let mid = project(model, [0.0, 0.0], 0.0, medium);
            assert_eq!(far.kind(), MarkerKind::Pentagon);
            assert_eq!(mid.kind(), MarkerKind::Pentagon);
            assert_eq!(far.vertices().len(), PENTAGON_VERTEX_COUNT);
            assert_eq!(mid.vertices().len(), PENTAGON_VERTEX_COUNT);

            // Non-scalable: identical screen-space width & length across zoom levels.
            let [far_w, far_h] = bounding_size(far.vertices());
            let [mid_w, mid_h] = bounding_size(mid.vertices());
            assert!((far_w - expected_w).abs() < 1e-6);
            assert!((far_h - expected_h).abs() < 1e-6);
            assert!((mid_w - expected_w).abs() < 1e-6);
            assert!((mid_h - expected_h).abs() < 1e-6);
        }

        // Verify strict 2 px step down from Heavy -> Medium -> Light.
        assert_eq!(PENTAGON_HEAVY_WIDTH_PX - PENTAGON_MEDIUM_WIDTH_PX, 2.0);
        assert_eq!(PENTAGON_MEDIUM_WIDTH_PX - PENTAGON_LIGHT_WIDTH_PX, 2.0);
        assert_eq!(PENTAGON_HEAVY_LENGTH_PX - PENTAGON_MEDIUM_LENGTH_PX, 2.0);
        assert_eq!(PENTAGON_MEDIUM_LENGTH_PX - PENTAGON_LIGHT_LENGTH_PX, 2.0);
    }

    #[test]
    fn pentagon_nose_points_along_heading_with_square_body() {
        let bounds = MapBounds::from_points([[-2000.0, -2000.0], [2000.0, 2000.0]]).unwrap();
        let transform = SectorCamera::default().layout(bounds, [800.0, 800.0]);
        let center = transform.project([0.0, 0.0]);

        let north = project(AircraftModel::B737, [0.0, 0.0], 0.0, transform);
        assert_eq!(north.kind(), MarkerKind::Pentagon);
        let verts = north.vertices();
        assert_eq!(verts.len(), 5);
        // Nose apex points straight up (-y), flat aft edge spans full width at bottom.
        assert!((verts[0][0] - center[0]).abs() < 1e-6);
        assert!(verts[0][1] < verts[1][1] && verts[0][1] < verts[4][1]);
        assert!((verts[1][1] - verts[4][1]).abs() < 1e-6);
        assert!((verts[2][1] - verts[3][1]).abs() < 1e-6);
        assert!((verts[1][0] - verts[2][0]).abs() < 1e-6);
        assert!((verts[3][0] - verts[4][0]).abs() < 1e-6);

        let east = project(AircraftModel::B737, [0.0, 0.0], 90.0, transform);
        assert!(east.vertices()[0][0] > center[0]);
        assert!((east.vertices()[0][1] - center[1]).abs() < 1e-6);

        let south = project(AircraftModel::B737, [0.0, 0.0], 180.0, transform);
        assert!(south.vertices()[0][1] > center[1]);
        assert!((south.vertices()[0][0] - center[0]).abs() < 1e-6);

        let west = project(AircraftModel::B737, [0.0, 0.0], 270.0, transform);
        assert!(west.vertices()[0][0] < center[0]);
        assert!((west.vertices()[0][1] - center[1]).abs() < 1e-6);
    }

    #[test]
    fn renders_exact_metric_silhouette_above_breakpoint() {
        let apron_bounds = MapBounds::from_points([[-100.0, -100.0], [100.0, 100.0]]).unwrap();
        let apron = SectorCamera::default().layout(apron_bounds, [800.0, 800.0]);

        let b737 = AircraftModel::B737;
        let marker = project(b737, [0.0, 0.0], 0.0, apron);
        assert_eq!(marker.kind(), MarkerKind::Silhouette);
        assert_eq!(marker.vertices().len(), SILHOUETTE_VERTEX_COUNT);
        let [w, h] = bounding_size(marker.vertices());
        assert!((h - b737.dimensions().length_m * apron.pixels_per_meter()).abs() < 1e-6);
        assert!((w - b737.dimensions().wingspan_m * apron.pixels_per_meter()).abs() < 1e-6);

        let c172 = AircraftModel::C172;
        let marker = project(c172, [0.0, 0.0], 90.0, apron);
        assert_eq!(marker.kind(), MarkerKind::Silhouette);
        let [w, h] = bounding_size(marker.vertices());
        assert!((w - c172.dimensions().length_m * apron.pixels_per_meter()).abs() < 1e-6);
        assert!((h - c172.dimensions().wingspan_m * apron.pixels_per_meter()).abs() < 1e-6);
    }

    #[test]
    fn projects_silhouette_heading_zero_upward_and_heading_ninety_rightward() {
        let bounds = MapBounds::from_points([[-100.0, -100.0], [100.0, 100.0]]).unwrap();
        let transform = SectorCamera::default().layout(bounds, [400.0, 400.0]);
        let center = transform.project([0.0, 0.0]);

        let north = project(AircraftModel::B737, [0.0, 0.0], 0.0, transform);
        assert_eq!(north.kind(), MarkerKind::Silhouette);
        assert!(
            north.vertices()[0][1] < center[1],
            "heading 0° nose should point up (-y)"
        );
        assert!((north.vertices()[0][0] - center[0]).abs() < 1e-6);

        let east = project(AircraftModel::B737, [0.0, 0.0], 90.0, transform);
        assert_eq!(east.kind(), MarkerKind::Silhouette);
        assert!(
            east.vertices()[0][0] > center[0],
            "heading 90° nose should point right (+x)"
        );
        assert!((east.vertices()[0][1] - center[1]).abs() < 1e-6);
    }

    #[test]
    fn guards_non_finite_inputs_without_producing_nan_vertices() {
        let model = AircraftModel::A320;
        assert!(model.uses_pentagon(f64::NAN));
        assert!(model.uses_pentagon(0.0));
        assert!(model.uses_pentagon(-1.0));
        let poly = model.world_polygon([10.0, 20.0], f64::NAN);
        assert!(poly.iter().all(|[x, y]| x.is_finite() && y.is_finite()));
        let pent = pentagon_screen_polygon(model, [100.0, 200.0], f64::NAN);
        assert!(pent.iter().all(|[x, y]| x.is_finite() && y.is_finite()));
    }
}
