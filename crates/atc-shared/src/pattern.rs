//! Runway-referenced VFR aerodrome traffic pattern types and geometry.
//!
//! Shared between `atc-server` (authoritative 1 Hz circuit simulation) and `atc-client`
//! (published pattern loading and 2D circuit visualization) so both sides compute the
//! exact same circuit corners and leg courses from `RWY-<designator>-TORA`/`TDZ` anchors.

use serde::{Deserialize, Serialize};

use crate::ground::{AnchorCapability, GroundAnchor};

/// Fixed VFR traffic pattern height above ground/aerodrome baseline (feet).
pub const DEFAULT_PATTERN_HEIGHT_FT: f32 = 1_000.0;
/// Minimum height above ground required before turning from `UPWIND` onto `CROSSWIND`.
pub const UPWIND_TURN_MIN_HEIGHT_FT: f32 = 500.0;
/// Overhead join crossing height above ground (pattern height + 500 ft).
pub const OVERHEAD_JOIN_HEIGHT_FT: f32 = 1_500.0;
/// Default lateral distance of the downwind leg abeam the runway centerline (nautical miles).
pub const DEFAULT_DOWNWIND_OFFSET_NM: f64 = 1.2;
/// Default upwind distance past the departure runway threshold to the published crosswind leg (NM).
pub const DEFAULT_UPWIND_EXTENSION_NM: f64 = 0.7;
/// Default final approach leg length before the approach threshold (NM).
pub const DEFAULT_BASE_EXTENSION_NM: f64 = 1.2;

const METRES_PER_NM: f64 = 1_852.0;
const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;
const FALLBACK_RUNWAY_LENGTH_M: f64 = 2_500.0;

#[must_use]
pub const fn default_downwind_offset_nm() -> f64 {
    DEFAULT_DOWNWIND_OFFSET_NM
}

#[must_use]
pub const fn default_upwind_extension_nm() -> f64 {
    DEFAULT_UPWIND_EXTENSION_NM
}

#[must_use]
pub const fn default_base_extension_nm() -> f64 {
    DEFAULT_BASE_EXTENSION_NM
}

#[must_use]
pub const fn default_pattern_altitude_ft() -> f32 {
    DEFAULT_PATTERN_HEIGHT_FT
}

/// Direction of turns around a runway traffic pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternDirection {
    /// Standard left-hand traffic pattern (counter-clockwise turns).
    #[default]
    Left,
    /// Right-hand traffic pattern (clockwise turns).
    Right,
}

impl PatternDirection {
    /// Signed perpendicular multiplier relative to runway course (`-1.0` left, `+1.0` right).
    #[must_use]
    pub const fn sign(self) -> f64 {
        match self {
            Self::Left => -1.0,
            Self::Right => 1.0,
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Left => "L",
            Self::Right => "R",
        }
    }
}

/// Automatically tracked traffic pattern leg state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternLeg {
    Upwind,
    Crosswind,
    Downwind,
    BaseToFinal,
}

impl PatternLeg {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Upwind => "UPWIND",
            Self::Crosswind => "CROSSWIND",
            Self::Downwind => "DOWNWIND",
            Self::BaseToFinal => "BASE-TO-FINAL",
        }
    }
}

/// Active tactical maneuver override while flying a traffic pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternManeuver {
    #[default]
    Normal,
    /// Continue flying the upwind course past the crosswind turn until resumed.
    ExtendedUpwind,
    /// Continue flying the downwind course past the base turn until resumed.
    ExtendedDownwind,
    /// Continuous 360° left orbit until resumed.
    OrbitLeft,
    /// Continuous 360° right orbit until resumed.
    OrbitRight,
}

impl PatternManeuver {
    #[must_use]
    pub const fn is_orbit(self) -> bool {
        matches!(self, Self::OrbitLeft | Self::OrbitRight)
    }
}

/// Authoritative VFR traffic pattern tracking state attached to an aircraft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrafficPatternState {
    pub runway: String,
    pub direction: PatternDirection,
    pub leg: PatternLeg,
    #[serde(default, skip_serializing_if = "is_default")]
    pub maneuver: PatternManeuver,
    /// Sector VFR reporting point currently being flown to before entering `leg`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joining_via: Option<String>,
    /// True while crossing midfield overhead before descending into `Downwind`.
    #[serde(default, skip_serializing_if = "is_default")]
    pub overhead_joining: bool,
}

impl TrafficPatternState {
    /// Landing clearances in a traffic pattern are issuable only on `BASE-TO-FINAL`
    /// once established in the pattern (not orbiting, not still inbound to a VFR point or overhead).
    #[must_use]
    pub const fn can_accept_landing(&self) -> bool {
        matches!(self.leg, PatternLeg::BaseToFinal)
            && matches!(self.maneuver, PatternManeuver::Normal)
            && self.joining_via.is_none()
            && !self.overhead_joining
    }
}

/// Entry method for joining a runway's VFR traffic pattern while airborne.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PatternJoinMode {
    /// Join directly onto the requested traffic pattern leg.
    Direct { leg: PatternLeg },
    /// Cross overhead midfield at `1,500 ft` and join `Downwind` at `1,000 ft`.
    Overhead,
    /// Fly via a named sector VFR reporting point, then enter `target_leg`.
    ViaVfrPoint {
        point_name: String,
        target_leg: PatternLeg,
    },
}

/// Exit trajectory when departing a VFR traffic pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PatternDeparture {
    /// Depart the pattern on a commanded true heading in degrees (`[0, 360)`).
    Heading { heading_deg: f32 },
    /// Depart the pattern directly toward a named sector VFR reporting point.
    ViaVfrPoint { point_name: String },
}

/// Published per-runway VFR traffic pattern specification loaded from airport anchor files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficPatternDefinition {
    pub runway: String,
    pub direction: PatternDirection,
    #[serde(default = "default_pattern_altitude_ft")]
    pub pattern_altitude_ft: f32,
    #[serde(default = "default_downwind_offset_nm")]
    pub downwind_offset_nm: f64,
    #[serde(default = "default_upwind_extension_nm")]
    pub upwind_extension_nm: f64,
    #[serde(default = "default_base_extension_nm")]
    pub base_extension_nm: f64,
}

/// Named sector VFR reporting point carried in the session catalog for VFR join/departure commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VfrReportingPoint {
    pub name: String,
    pub lat_deg: f64,
    pub lon_deg: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub altitude_ft: Option<u32>,
}

/// Resolved runway-referenced traffic pattern geometry in both local runway metres and WGS84.
#[derive(Debug, Clone, PartialEq)]
pub struct TrafficPatternGeometry {
    pub runway: String,
    pub direction: PatternDirection,
    pub tdz_lat_deg: f64,
    pub tdz_lon_deg: f64,
    pub course_deg: f64,
    pub crosswind_course_deg: f64,
    pub downwind_course_deg: f64,
    pub base_course_deg: f64,
    pub threshold_along_m: f64,
    pub departure_end_along_m: f64,
    pub upwind_turn_along_m: f64,
    pub base_turn_along_m: f64,
    pub downwind_offset_m: f64,
    pub pattern_height_ft: f32,
    pub upwind_turn_point: (f64, f64),
    pub downwind_entry_point: (f64, f64),
    pub base_turn_point: (f64, f64),
    pub final_turn_point: (f64, f64),
    east_scale: f64,
    fwd: [f64; 2],
    side: [f64; 2],
}

impl TrafficPatternGeometry {
    /// Build runway-referenced traffic pattern geometry from the session anchor catalog and
    /// optional published pattern definitions.
    ///
    /// Uses the published definition for `runway` when present; otherwise falls back to standard
    /// ICAO left-hand geometry with default leg offsets derived from the runway's `TDZ`/`TORA`
    /// anchors. An explicit `direction_override` always takes precedence over the published default.
    #[must_use]
    pub fn resolve(
        anchors: &[GroundAnchor],
        published: &[TrafficPatternDefinition],
        runway: &str,
        direction_override: Option<PatternDirection>,
    ) -> Option<Self> {
        let normalized = normalize_runway_designator(runway)?;
        let own_tdz = find_runway_anchor(anchors, &normalized, AnchorCapability::Tdz)?;
        let own_tora = find_runway_anchor(anchors, &normalized, AnchorCapability::Tora);
        let far_designator = reciprocal_runway_designator(&normalized)?;
        let far_tdz = find_runway_anchor(anchors, &far_designator, AnchorCapability::Tdz);
        let far_tora = find_runway_anchor(anchors, &far_designator, AnchorCapability::Tora);

        let east_scale = (METRES_PER_DEGREE * own_tdz.lat_deg.to_radians().cos()).max(f64::EPSILON);
        let project = |lat_deg: f64, lon_deg: f64| -> [f64; 2] {
            [
                wrap_longitude(lon_deg - own_tdz.lon_deg) * east_scale,
                (lat_deg - own_tdz.lat_deg) * METRES_PER_DEGREE,
            ]
        };

        let course_deg = match far_tdz.or(far_tora) {
            Some(far) => {
                let [east, north] = project(far.lat_deg, far.lon_deg);
                east.atan2(north).to_degrees().rem_euclid(360.0)
            }
            None => {
                let (number, _) = parse_runway_designator(&normalized)?;
                f64::from(number) * 10.0 % 360.0
            }
        };

        let published_def = published
            .iter()
            .find(|def| def.runway.eq_ignore_ascii_case(&normalized));
        let direction = direction_override
            .or_else(|| published_def.map(|def| def.direction))
            .unwrap_or(PatternDirection::Left);
        let pattern_height_ft = published_def
            .map_or(DEFAULT_PATTERN_HEIGHT_FT, |def| def.pattern_altitude_ft)
            .max(500.0);
        let downwind_offset_nm = published_def
            .map_or(DEFAULT_DOWNWIND_OFFSET_NM, |def| def.downwind_offset_nm)
            .max(0.5);
        let upwind_extension_nm = published_def
            .map_or(DEFAULT_UPWIND_EXTENSION_NM, |def| def.upwind_extension_nm)
            .max(0.2);
        let base_extension_nm = published_def
            .map_or(DEFAULT_BASE_EXTENSION_NM, |def| def.base_extension_nm)
            .max(0.5);

        let (sin_c, cos_c) = course_deg.to_radians().sin_cos();
        let fwd = [sin_c, cos_c];
        let sign = direction.sign();
        let side = [sign * cos_c, -sign * sin_c];

        let along_of = |anchor: &GroundAnchor| -> f64 {
            let [e, n] = project(anchor.lat_deg, anchor.lon_deg);
            e * fwd[0] + n * fwd[1]
        };
        let threshold_along_m = own_tora.map_or(0.0, |a| along_of(a).min(0.0));
        let departure_end_along_m = far_tora
            .or(far_tdz)
            .map_or(FALLBACK_RUNWAY_LENGTH_M, |a| along_of(a).max(500.0));

        let downwind_offset_m = downwind_offset_nm * METRES_PER_NM;
        let upwind_turn_along_m = departure_end_along_m + upwind_extension_nm * METRES_PER_NM;
        let base_turn_along_m = threshold_along_m - base_extension_nm * METRES_PER_NM;

        let crosswind_course_deg = (course_deg + 90.0 * sign).rem_euclid(360.0);
        let downwind_course_deg = (course_deg + 180.0).rem_euclid(360.0);
        let base_course_deg = (course_deg - 90.0 * sign).rem_euclid(360.0);

        let mut geom = Self {
            runway: normalized,
            direction,
            tdz_lat_deg: own_tdz.lat_deg,
            tdz_lon_deg: own_tdz.lon_deg,
            course_deg,
            crosswind_course_deg,
            downwind_course_deg,
            base_course_deg,
            threshold_along_m,
            departure_end_along_m,
            upwind_turn_along_m,
            base_turn_along_m,
            downwind_offset_m,
            pattern_height_ft,
            upwind_turn_point: (0.0, 0.0),
            downwind_entry_point: (0.0, 0.0),
            base_turn_point: (0.0, 0.0),
            final_turn_point: (0.0, 0.0),
            east_scale,
            fwd,
            side,
        };
        geom.upwind_turn_point = geom.from_local(upwind_turn_along_m, 0.0);
        geom.downwind_entry_point = geom.from_local(upwind_turn_along_m, downwind_offset_m);
        geom.base_turn_point = geom.from_local(base_turn_along_m, downwind_offset_m);
        geom.final_turn_point = geom.from_local(base_turn_along_m, 0.0);
        Some(geom)
    }

    /// Project a `(lat_deg, lon_deg)` point into `(along_m, side_m)` relative to `TDZ`,
    /// where `along_m` increases along the runway course and `side_m` increases toward the pattern side.
    #[must_use]
    pub fn to_local(&self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        let east = wrap_longitude(lon_deg - self.tdz_lon_deg) * self.east_scale;
        let north = (lat_deg - self.tdz_lat_deg) * METRES_PER_DEGREE;
        let along_m = east * self.fwd[0] + north * self.fwd[1];
        let side_m = east * self.side[0] + north * self.side[1];
        (along_m, side_m)
    }

    /// Unproject `(along_m, side_m)` from the runway frame back into `(lat_deg, lon_deg)`.
    #[must_use]
    pub fn from_local(&self, along_m: f64, side_m: f64) -> (f64, f64) {
        let east = along_m * self.fwd[0] + side_m * self.side[0];
        let north = along_m * self.fwd[1] + side_m * self.side[1];
        (
            self.tdz_lat_deg + north / METRES_PER_DEGREE,
            wrap_longitude(self.tdz_lon_deg + east / self.east_scale),
        )
    }

    /// Four ordered circuit corner coordinates `(lat_deg, lon_deg)`:
    /// `[upwind_turn, downwind_entry, base_turn, final_turn]`.
    #[must_use]
    pub const fn circuit_corners(&self) -> [(f64, f64); 4] {
        [
            self.upwind_turn_point,
            self.downwind_entry_point,
            self.base_turn_point,
            self.final_turn_point,
        ]
    }

    /// Midfield point along the runway centerline `(along_m, 0.0)`.
    #[must_use]
    pub fn midfield_along_m(&self) -> f64 {
        0.5 * (self.threshold_along_m + self.departure_end_along_m)
    }
}

/// Normalize a runway designator such as `36l` → `36L` or `07` → `07`.
#[must_use]
pub fn normalize_runway_designator(designator: &str) -> Option<String> {
    parse_runway_designator(designator).map(|(number, side)| format!("{number:02}{side}"))
}

/// Compute the reciprocal runway designator (`36L` ↔ `18R`, `07` ↔ `25`).
#[must_use]
pub fn reciprocal_runway_designator(designator: &str) -> Option<String> {
    let (number, side) = parse_runway_designator(designator)?;
    let reciprocal_side = match side {
        "L" => "R",
        "R" => "L",
        other => other,
    };
    Some(format!("{:02}{reciprocal_side}", (number + 17) % 36 + 1))
}

/// Extract a normalized runway designator from an anchor ID such as `RWY-36L-TDZ`.
#[must_use]
pub fn runway_designator_from_anchor_id(anchor_id: &str) -> Option<String> {
    let mut parts = anchor_id.split('-');
    let (Some(prefix), Some(designator), Some(_kind), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if !prefix.eq_ignore_ascii_case("RWY") {
        return None;
    }
    normalize_runway_designator(designator)
}

fn parse_runway_designator(designator: &str) -> Option<(u8, &'static str)> {
    let trimmed = designator.trim();
    let bytes = trimmed.as_bytes();
    let (digits_slice, side) = match bytes.last().copied() {
        Some(b'L' | b'l') => (&trimmed[..trimmed.len() - 1], "L"),
        Some(b'C' | b'c') => (&trimmed[..trimmed.len() - 1], "C"),
        Some(b'R' | b'r') => (&trimmed[..trimmed.len() - 1], "R"),
        _ => (trimmed, ""),
    };
    if digits_slice.len() != 2 || !digits_slice.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number: u8 = digits_slice.parse().ok()?;
    (1..=36).contains(&number).then_some((number, side))
}

fn find_runway_anchor<'a>(
    anchors: &'a [GroundAnchor],
    designator: &str,
    capability: AnchorCapability,
) -> Option<&'a GroundAnchor> {
    let suffix = match capability {
        AnchorCapability::Tdz => "TDZ",
        AnchorCapability::Tora => "TORA",
        _ => return None,
    };
    anchors.iter().find(|anchor| {
        if !anchor.capabilities.contains(&capability) {
            return false;
        }
        let mut parts = anchor.id.as_str().split('-');
        matches!(
            (parts.next(), parts.next(), parts.next(), parts.next()),
            (Some(prefix), Some(rwy), Some(kind), None)
                if prefix.eq_ignore_ascii_case("RWY")
                    && rwy.eq_ignore_ascii_case(designator)
                    && kind.eq_ignore_ascii_case(suffix)
        )
    })
}

fn wrap_longitude(degrees: f64) -> f64 {
    if (-180.0..=180.0).contains(&degrees) {
        degrees
    } else {
        (degrees + 180.0).rem_euclid(360.0) - 180.0
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::AnchorSpeedClass;

    fn ukbb_36l_18r_anchors() -> Vec<GroundAnchor> {
        let anchor =
            |id: &str, lat_deg: f64, lon_deg: f64, caps: &[AnchorCapability]| GroundAnchor {
                id: id.into(),
                lat_deg,
                lon_deg,
                speed_class: AnchorSpeedClass::Main,
                capabilities: caps.to_vec(),
            };
        use AnchorCapability::{Taxi, Tdz, Tora};
        vec![
            anchor("RWY-36L-TORA", 50.321_247_5, 30.879_337_5, &[Taxi, Tora]),
            anchor("RWY-36L-TDZ", 50.324_584_2, 30.879_592_4, &[Tdz]),
            anchor("RWY-18R-TDZ", 50.348_259_5, 30.881_309_3, &[Tdz]),
            anchor("RWY-18R-TORA", 50.351_713_9, 30.881_580_6, &[Taxi, Tora]),
        ]
    }

    #[test]
    fn ukbb_36l_left_and_18r_right_published_patterns_both_lie_west_of_the_runway() {
        let anchors = ukbb_36l_18r_anchors();
        let published = vec![
            TrafficPatternDefinition {
                runway: "36L".into(),
                direction: PatternDirection::Left,
                pattern_altitude_ft: DEFAULT_PATTERN_HEIGHT_FT,
                downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
                upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
                base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
            },
            TrafficPatternDefinition {
                runway: "18R".into(),
                direction: PatternDirection::Right,
                pattern_altitude_ft: DEFAULT_PATTERN_HEIGHT_FT,
                downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
                upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
                base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
            },
        ];

        let g36 = TrafficPatternGeometry::resolve(&anchors, &published, "36l", None).unwrap();
        assert_eq!(g36.runway, "36L");
        assert_eq!(g36.direction, PatternDirection::Left);
        assert_eq!(g36.pattern_height_ft, 1_000.0);
        assert!(
            (g36.course_deg - 2.6).abs() < 1.0,
            "36L course {}",
            g36.course_deg
        );
        // Left-hand of northbound 36L puts downwind strictly WEST of the runway.
        assert!(g36.downwind_entry_point.1 < g36.tdz_lon_deg - 0.02);
        assert!(g36.base_turn_point.1 < g36.tdz_lon_deg - 0.02);
        // Upwind turn is north of departure end, base turn is south of threshold.
        assert!(g36.upwind_turn_point.0 > 50.351_7);
        assert!(g36.base_turn_point.0 < 50.321_2);

        let g18 = TrafficPatternGeometry::resolve(&anchors, &published, "18R", None).unwrap();
        assert_eq!(g18.runway, "18R");
        assert_eq!(g18.direction, PatternDirection::Right);
        assert_eq!(g18.pattern_height_ft, 1_000.0);
        assert!(
            (g18.course_deg - 182.6).abs() < 1.0,
            "18R course {}",
            g18.course_deg
        );
        // Right-hand of southbound 18R ALSO puts downwind strictly WEST of the runway.
        assert!(g18.downwind_entry_point.1 < g18.tdz_lon_deg - 0.02);
        assert!(g18.base_turn_point.1 < g18.tdz_lon_deg - 0.02);
        // Upwind turn is south of 36L end, base turn is north of 18R end.
        assert!(g18.upwind_turn_point.0 < 50.321_2);
        assert!(g18.base_turn_point.0 > 50.351_7);

        // Local projection round-trips accurately across all four corners.
        for corner in g36.circuit_corners() {
            let (along, side) = g36.to_local(corner.0, corner.1);
            let (lat, lon) = g36.from_local(along, side);
            assert!((lat - corner.0).abs() < 1e-7);
            assert!((lon - corner.1).abs() < 1e-7);
        }
    }

    #[test]
    fn unpublished_runway_falls_back_to_left_hand_and_respects_direction_override() {
        let anchors = ukbb_36l_18r_anchors();
        let fallback = TrafficPatternGeometry::resolve(&anchors, &[], "18R", None).unwrap();
        assert_eq!(fallback.direction, PatternDirection::Left);
        // Left-hand of southbound 18R is EAST of the runway.
        assert!(fallback.downwind_entry_point.1 > fallback.tdz_lon_deg + 0.02);

        let right_override =
            TrafficPatternGeometry::resolve(&anchors, &[], "18R", Some(PatternDirection::Right))
                .unwrap();
        assert_eq!(right_override.direction, PatternDirection::Right);
        assert!(right_override.downwind_entry_point.1 < right_override.tdz_lon_deg - 0.02);
    }

    #[test]
    fn traffic_pattern_state_landing_gate_and_serde_roundtrip() {
        let mut state = TrafficPatternState {
            runway: "36L".into(),
            direction: PatternDirection::Left,
            leg: PatternLeg::Downwind,
            maneuver: PatternManeuver::Normal,
            joining_via: None,
            overhead_joining: false,
        };
        assert!(!state.can_accept_landing());

        state.leg = PatternLeg::BaseToFinal;
        assert!(state.can_accept_landing());

        state.maneuver = PatternManeuver::OrbitLeft;
        assert!(!state.can_accept_landing());

        state.maneuver = PatternManeuver::Normal;
        state.joining_via = Some("BRAVO".into());
        assert!(!state.can_accept_landing());

        state.joining_via = None;
        state.overhead_joining = true;
        assert!(!state.can_accept_landing());

        state.overhead_joining = false;
        let wire = serde_json::to_value(&state).unwrap();
        assert_eq!(wire["leg"], "base_to_final");
        assert_eq!(wire.get("maneuver"), None);
        let decoded: TrafficPatternState = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded, state);
    }
}
