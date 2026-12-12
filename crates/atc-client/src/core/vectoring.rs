use atc_shared::{
    aircraft::{
        normalize_aviation_heading, AircraftState, FlightRuleType, MovementMode, TurnDirection,
    },
    pattern::PatternDirection,
    performance::AircraftPerformance,
    protocol::TrainerCommand,
    GroundState,
};
use gpui::{Bounds, Pixels, Point, SharedString};

use crate::sector::Airport;

use super::camera::{project_map_point, viewport, MapBounds, SectorCamera};

const METRES_PER_NM: f64 = 1_852.0;
/// Minimum screen distance (px) from the aircraft before rendering a live heading vector.
const MIN_VECTOR_DISTANCE_PX: f64 = 8.0;
/// Minimum angular delta (degrees) before showing a Left/Right turn indicator in Auto mode.
const MIN_TURN_INDICATOR_DEG: f64 = 2.5;

/// Quick-preset submenu currently expanded in the airborne IFR context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AirborneMenuSubmenu {
    Altitude,
    Speed,
}

/// Inline numeric field currently open for editing inside the `AIRBORNE` section of
/// `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AirborneEditField {
    Heading,
    Altitude,
    Speed,
}

/// How interactive heading vectoring was entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorTrigger {
    /// Held `Ctrl` while an airborne IFR aircraft was selected; releasing `Ctrl` cancels.
    ControlHold,
    /// Clicked `Vector Heading…` in the context menu or `Vector` in `AIRCRAFT CONTROL`.
    Manual,
}

/// Pure view-model for the live solid-orange heading vector painted on the radar canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorOverlayModel {
    pub origin: Point<Pixels>,
    pub cursor: Point<Pixels>,
    pub current_heading_deg: f32,
    pub target_heading_deg: u16,
    pub turn_direction: TurnDirection,
    pub effective_turn: Option<PatternDirection>,
    pub distance_nm: f32,
    pub badge_text: SharedString,
}

/// Returns `true` when an aircraft is eligible for instructor airborne vectoring commands.
///
/// Per Phase 5 rules, only airborne **IFR** aircraft outside a VFR traffic pattern are vectorable.
#[must_use]
pub fn is_vectorable_ifr(aircraft: &AircraftState) -> bool {
    aircraft.physical.ground_state == GroundState::Flight
        && aircraft.physical.movement_mode == MovementMode::Airborne
        && aircraft.flight_plan.flight_rules == FlightRuleType::Ifr
        && aircraft.physical.traffic_pattern.is_none()
}

/// Rounds a continuous bearing in degrees to the nearest `5°` aviation heading in `5..=360`
/// (with North represented as `360`).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rem_euclid(360.0) rounded to nearest 5 is guaranteed in 0..=360"
)]
pub fn round_heading_to_5(bearing_deg: f64) -> u16 {
    if !bearing_deg.is_finite() {
        return 360;
    }
    let norm = bearing_deg.rem_euclid(360.0);
    let rounded = (((norm / 5.0).round() as u16) * 5) % 360;
    if rounded == 0 {
        360
    } else {
        rounded
    }
}

/// Determines the visual turn direction (`Left` / `Right`) from `current_heading_deg` to
/// `target_heading_deg` given `preference`.
#[must_use]
pub fn effective_turn_direction(
    current_heading_deg: f32,
    target_heading_deg: u16,
    preference: TurnDirection,
) -> Option<PatternDirection> {
    let current = if current_heading_deg.is_finite() {
        f64::from(current_heading_deg).rem_euclid(360.0)
    } else {
        0.0
    };
    let target = f64::from(target_heading_deg % 360);
    let cw = (target - current).rem_euclid(360.0);
    let aligned = cw <= MIN_TURN_INDICATOR_DEG || (360.0 - cw) <= MIN_TURN_INDICATOR_DEG;
    if aligned {
        return None;
    }
    match preference {
        TurnDirection::Left => Some(PatternDirection::Left),
        TurnDirection::Right => Some(PatternDirection::Right),
        TurnDirection::Shortest => {
            if cw <= 180.0 {
                Some(PatternDirection::Right)
            } else {
                Some(PatternDirection::Left)
            }
        }
    }
}

/// Computes the live heading vector geometry and cursor badge from `aircraft` to `cursor`.
#[must_use]
pub(crate) fn compute_cursor_vector(
    aircraft: &AircraftState,
    airport: &Airport,
    camera: SectorCamera,
    airport_bounds: MapBounds,
    map_bounds: Bounds<Pixels>,
    cursor: Point<Pixels>,
    turn_direction: TurnDirection,
) -> Option<VectorOverlayModel> {
    if !is_vectorable_ifr(aircraft) {
        return None;
    }
    let transform = camera.layout(airport_bounds, viewport(map_bounds));
    let world = airport.project_geo(aircraft.physical.lat_deg, aircraft.physical.lon_deg);
    let origin = project_map_point(transform, map_bounds.origin, world);
    let dx = f64::from(cursor.x - origin.x);
    let dy = f64::from(cursor.y - origin.y);
    let dist_px = dx.hypot(dy);
    if !dist_px.is_finite() || dist_px < MIN_VECTOR_DISTANCE_PX {
        return None;
    }
    // Map canvas is north-up (+x = East, -y = North).
    let bearing_deg = dx.atan2(-dy).to_degrees().rem_euclid(360.0);
    let target_heading_deg = round_heading_to_5(bearing_deg);
    let effective_turn = effective_turn_direction(
        aircraft.physical.heading_deg,
        target_heading_deg,
        turn_direction,
    );
    let ppm = transform.pixels_per_meter().max(f64::EPSILON);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "visual distance readout in nautical miles fits comfortably in f32"
    )]
    let distance_nm = (dist_px / ppm / METRES_PER_NM) as f32;
    let turn_tag = match effective_turn {
        Some(PatternDirection::Left) => " L",
        Some(PatternDirection::Right) => " R",
        None => "",
    };
    let badge_text = format!("{target_heading_deg:03}°{turn_tag} · {distance_nm:.1}NM").into();

    Some(VectorOverlayModel {
        origin,
        cursor,
        current_heading_deg: aircraft.physical.heading_deg,
        target_heading_deg,
        turn_direction,
        effective_turn,
        distance_nm,
        badge_text,
    })
}

/// Returns status-bar guidance text while heading vectoring is active.
#[must_use]
pub const fn vectoring_prompt(
    trigger: VectorTrigger,
    turn_direction: TurnDirection,
) -> &'static str {
    match (trigger, turn_direction) {
        (VectorTrigger::ControlHold, TurnDirection::Shortest) => {
            "Vectoring (Ctrl): Click map to assign heading · L/R forces turn · Release Ctrl to cancel"
        }
        (VectorTrigger::ControlHold, TurnDirection::Left) => {
            "Vectoring LEFT (Ctrl): Click map to assign heading · A/R changes turn · Release Ctrl to cancel"
        }
        (VectorTrigger::ControlHold, TurnDirection::Right) => {
            "Vectoring RIGHT (Ctrl): Click map to assign heading · A/L changes turn · Release Ctrl to cancel"
        }
        (VectorTrigger::Manual, TurnDirection::Shortest) => {
            "Vectoring: Click map to assign heading · L/R forces turn · Esc or Right-click to cancel"
        }
        (VectorTrigger::Manual, TurnDirection::Left) => {
            "Vectoring LEFT: Click map to assign heading · A/R changes turn · Esc or Right-click to cancel"
        }
        (VectorTrigger::Manual, TurnDirection::Right) => {
            "Vectoring RIGHT: Click map to assign heading · A/L changes turn · Esc or Right-click to cancel"
        }
    }
}

/// Compact quick-preset altitudes (ft MSL) for the airborne IFR context menu.
#[must_use]
pub fn altitude_presets_ft(aircraft: &AircraftState) -> Vec<i32> {
    const CANDIDATES: &[i32] = &[1_500, 2_000, 3_000, 4_000, 5_000, 6_000, 8_000, 10_000];
    let max_alt = AircraftPerformance::for_model(aircraft.model()).max_altitude_i32();
    CANDIDATES
        .iter()
        .copied()
        .filter(|&alt| alt <= max_alt)
        .collect()
}

/// Compact quick-preset speeds (kt TAS) within the aircraft's operating speed envelope.
#[must_use]
pub fn speed_presets_kt(aircraft: &AircraftState) -> Vec<u16> {
    let perf = AircraftPerformance::for_model(aircraft.model());
    let (min_kt, max_kt) = perf.speed_envelope_kt();
    let candidates: &[u16] = if min_kt >= 120 {
        &[140, 160, 180, 200, 220, 250]
    } else {
        &[70, 80, 90, 100, 110, 120]
    };
    candidates
        .iter()
        .copied()
        .filter(|&spd| spd >= min_kt && spd <= max_kt)
        .collect()
}

/// Formats an altitude (ft MSL) concisely for menus and control summaries.
#[must_use]
pub fn format_altitude_label(altitude_ft: i32, transition_altitude_ft: i32) -> SharedString {
    if altitude_ft >= transition_altitude_ft && altitude_ft % 100 == 0 {
        format!("FL{:03}", altitude_ft / 100).into()
    } else {
        format!("{altitude_ft} ft").into()
    }
}

/// Parses an instructor heading input (`0..=360`, normalized to `1..=360`).
pub fn parse_heading_input(raw: &str) -> Result<u16, &'static str> {
    let trimmed = raw.trim().trim_end_matches('°');
    let parsed: u16 = trimmed
        .parse()
        .map_err(|_| "Enter a heading between 001 and 360")?;
    normalize_aviation_heading(parsed).ok_or("Enter a heading between 001 and 360")
}

/// Parses an instructor altitude input in feet (`3000`) or flight level (`FL050`, `F050`, `FL50`).
pub fn parse_altitude_input(raw: &str, max_altitude_ft: i32) -> Result<i32, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("Enter 0–{max_altitude_ft} ft or FL"));
    }
    let upper = trimmed.to_ascii_uppercase();
    let feet = if let Some(fl) = upper.strip_prefix("FL").or_else(|| upper.strip_prefix('F')) {
        let level: i32 = fl
            .trim()
            .parse()
            .map_err(|_| format!("Enter 0–{max_altitude_ft} ft or FL"))?;
        level
            .checked_mul(100)
            .ok_or_else(|| format!("Altitude must be 0–{max_altitude_ft} ft"))?
    } else {
        let digits = upper.strip_suffix("FT").unwrap_or(&upper).trim();
        digits
            .parse::<i32>()
            .map_err(|_| format!("Enter 0–{max_altitude_ft} ft or FL"))?
    };
    if feet < 0 || feet > max_altitude_ft {
        return Err(format!("Altitude must be 0–{max_altitude_ft} ft"));
    }
    Ok(feet)
}

/// Parses an instructor TAS input and validates it against `performance.speed_envelope_kt()`.
pub fn parse_speed_input(raw: &str, performance: AircraftPerformance) -> Result<u16, String> {
    let (min_kt, max_kt) = performance.speed_envelope_kt();
    let upper = raw.trim().to_ascii_uppercase();
    let digits = upper.strip_suffix("KT").unwrap_or(&upper).trim();
    let speed: u16 = digits
        .parse()
        .map_err(|_| format!("Enter {min_kt}–{max_kt} kt"))?;
    if speed < min_kt || speed > max_kt {
        return Err(format!("Speed must be {min_kt}–{max_kt} kt"));
    }
    Ok(speed)
}

/// Builds `TrainerCommand::AssignHeading` if `aircraft` is vectorable IFR and `heading_deg` is valid.
#[must_use]
pub fn build_assign_heading_command(
    aircraft: &AircraftState,
    heading_deg: u16,
    turn_direction: TurnDirection,
) -> Option<TrainerCommand> {
    if !is_vectorable_ifr(aircraft) {
        return None;
    }
    let normalized = normalize_aviation_heading(heading_deg)?;
    Some(TrainerCommand::AssignHeading {
        aircraft_id: aircraft.aircraft_id.clone(),
        heading_deg: normalized,
        turn_direction,
    })
}

/// Builds `TrainerCommand::AssignAltitude` if `aircraft` is vectorable IFR and within ceiling.
#[must_use]
pub fn build_assign_altitude_command(
    aircraft: &AircraftState,
    altitude_ft: i32,
) -> Option<TrainerCommand> {
    if !is_vectorable_ifr(aircraft) {
        return None;
    }
    let max_alt = AircraftPerformance::for_model(aircraft.model()).max_altitude_i32();
    if altitude_ft < 0 || altitude_ft > max_alt {
        return None;
    }
    Some(TrainerCommand::AssignAltitude {
        aircraft_id: aircraft.aircraft_id.clone(),
        altitude_ft,
    })
}

/// Builds `TrainerCommand::AssignSpeed` if `aircraft` is vectorable IFR and within speed envelope
/// (or `None` to resume normal phase speed).
#[must_use]
pub fn build_assign_speed_command(
    aircraft: &AircraftState,
    speed_kt: Option<u16>,
) -> Option<TrainerCommand> {
    if !is_vectorable_ifr(aircraft) {
        return None;
    }
    if let Some(spd) = speed_kt {
        let (min_kt, max_kt) = AircraftPerformance::for_model(aircraft.model()).speed_envelope_kt();
        if spd < min_kt || spd > max_kt {
            return None;
        }
    }
    Some(TrainerCommand::AssignSpeed {
        aircraft_id: aircraft.aircraft_id.clone(),
        speed_kt,
    })
}

/// Steps a heading in `1..=360` by a signed delta in degrees (wrapping cleanly into `1..=360`).
#[must_use]
pub const fn step_aviation_heading(base_deg: u16, delta_deg: i16) -> u16 {
    let base = (base_deg % 360) as i32;
    let wrapped = (base + delta_deg as i32).rem_euclid(360) as u16;
    if wrapped == 0 {
        360
    } else {
        wrapped
    }
}

/// Returns the aircraft's current heading rounded to `1..=360`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rem_euclid(360.0).round() is guaranteed finite in 0..=360"
)]
pub fn current_heading_u16(aircraft: &AircraftState) -> u16 {
    let raw = aircraft.physical.heading_deg;
    let norm = if raw.is_finite() {
        raw.rem_euclid(360.0)
    } else {
        0.0
    };
    let rounded = (norm.round() as u16) % 360;
    if rounded == 0 {
        360
    } else {
        rounded
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, MovementMode,
            PhysicalAircraftState, SquawkMode, StudentAircraftState, TurnDirection,
            WakeTurbulenceCategory,
        },
        ids::AircraftId,
        pattern::PatternDirection,
        performance::A320_PERFORMANCE,
        protocol::TrainerCommand,
        GroundState,
    };
    use gpui::{point, px, size, Bounds};

    use super::{
        altitude_presets_ft, build_assign_altitude_command, build_assign_heading_command,
        build_assign_speed_command, compute_cursor_vector, effective_turn_direction,
        is_vectorable_ifr, parse_altitude_input, parse_heading_input, parse_speed_input,
        round_heading_to_5, speed_presets_kt, step_aviation_heading,
    };
    use crate::{
        core::camera::{MapBounds, SectorCamera},
        sector,
    };

    fn sample_aircraft(
        flight_rules: FlightRuleType,
        ground_state: GroundState,
        aircraft_type: &str,
        wake: WakeTurbulenceCategory,
    ) -> AircraftState {
        let airborne = ground_state == GroundState::Flight;
        AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: aircraft_type.into(),
            wake_turbulence: wake,
            flight_plan: FlightPlan {
                flight_rules,
                departure_airfield: "UKBB".into(),
                destination_airfield: "UKLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(12_000),
                route: String::new(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg: 50.345,
                lon_deg: 30.895,
                heading_deg: 360.0,
                altitude_ft: if airborne { 2_500.0 } else { 0.0 },
                ground_speed_kt: if airborne { 180.0 } else { 0.0 },
                air_speed_kt: airborne.then_some(180.0),
                vertical_speed_fpm: 0.0,
                movement_mode: if airborne {
                    MovementMode::Airborne
                } else {
                    MovementMode::Holding
                },
                squawk_mode: SquawkMode::Charlie,
                squawk_code: Some("1000".into()),
                stand_label: None,
                ground_state,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    fn test_airport() -> crate::sector::Airport {
        let dir = tempfile::tempdir().unwrap();
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        let isc = dir.path().join("TEST.isc");
        std::fs::write(&isc, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.320;30.870;50.370;30.920;RUNWAY;\n",
        )
        .unwrap();
        sector::load(&isc).unwrap().airports.remove(0)
    }

    #[test]
    fn eligibility_and_command_builders_allow_only_airborne_ifr() {
        let ifr_air = sample_aircraft(
            FlightRuleType::Ifr,
            GroundState::Flight,
            "A320",
            WakeTurbulenceCategory::Medium,
        );
        let vfr_air = sample_aircraft(
            FlightRuleType::Vfr,
            GroundState::Flight,
            "C172",
            WakeTurbulenceCategory::Light,
        );
        let ifr_gnd = sample_aircraft(
            FlightRuleType::Ifr,
            GroundState::TaxiOut,
            "A320",
            WakeTurbulenceCategory::Medium,
        );

        assert!(is_vectorable_ifr(&ifr_air));
        assert!(!is_vectorable_ifr(&vfr_air));
        assert!(!is_vectorable_ifr(&ifr_gnd));

        assert!(build_assign_heading_command(&vfr_air, 270, TurnDirection::Shortest).is_none());
        assert!(build_assign_altitude_command(&vfr_air, 2_000).is_none());
        assert!(build_assign_speed_command(&vfr_air, Some(100)).is_none());

        assert!(matches!(
            build_assign_heading_command(&ifr_air, 0, TurnDirection::Left),
            Some(TrainerCommand::AssignHeading {
                heading_deg: 360,
                turn_direction: TurnDirection::Left,
                ..
            })
        ));
        assert!(build_assign_speed_command(&ifr_air, Some(90)).is_none());
        assert!(matches!(
            build_assign_speed_command(&ifr_air, Some(180)),
            Some(TrainerCommand::AssignSpeed {
                speed_kt: Some(180),
                ..
            })
        ));
        assert!(matches!(
            build_assign_speed_command(&ifr_air, None),
            Some(TrainerCommand::AssignSpeed { speed_kt: None, .. })
        ));
    }

    #[test]
    fn rounds_bearings_to_nearest_five_degrees_in_5_to_360() {
        assert_eq!(round_heading_to_5(0.0), 360);
        assert_eq!(round_heading_to_5(2.4), 360);
        assert_eq!(round_heading_to_5(2.6), 5);
        assert_eq!(round_heading_to_5(358.0), 360);
        assert_eq!(round_heading_to_5(273.0), 275);
        assert_eq!(round_heading_to_5(272.4), 270);
        assert_eq!(round_heading_to_5(-90.0), 270);
        assert_eq!(step_aviation_heading(360, -5), 355);
        assert_eq!(step_aviation_heading(355, 10), 5);
    }

    #[test]
    fn parses_heading_altitude_and_speed_inputs_with_envelope_checks() {
        assert_eq!(parse_heading_input("0"), Ok(360));
        assert_eq!(parse_heading_input("275°"), Ok(275));
        assert!(parse_heading_input("361").is_err());

        assert_eq!(parse_altitude_input("3000", 39_000), Ok(3_000));
        assert_eq!(parse_altitude_input("FL050", 39_000), Ok(5_000));
        assert_eq!(parse_altitude_input("f60", 39_000), Ok(6_000));
        assert!(parse_altitude_input("45000", 39_000).is_err());

        assert_eq!(parse_speed_input("180", A320_PERFORMANCE), Ok(180));
        assert_eq!(parse_speed_input("210kt", A320_PERFORMANCE), Ok(210));
        assert!(parse_speed_input("100", A320_PERFORMANCE).is_err());
        assert!(parse_speed_input("500", A320_PERFORMANCE).is_err());
    }

    #[test]
    fn cursor_vector_computes_five_degree_bearing_turn_and_distance() {
        let airport = test_airport();
        let ifr = sample_aircraft(
            FlightRuleType::Ifr,
            GroundState::Flight,
            "B738",
            WakeTurbulenceCategory::Medium,
        );
        let map_bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1000.0), px(1000.0)));
        let airport_bounds =
            MapBounds::from_points([[-10_000.0, -10_000.0], [10_000.0, 10_000.0]]).unwrap();
        let camera = SectorCamera::default();

        let transform = camera.layout(airport_bounds, super::viewport(map_bounds));
        let origin = super::project_map_point(
            transform,
            map_bounds.origin,
            airport.project_geo(ifr.physical.lat_deg, ifr.physical.lon_deg),
        );

        // Cursor directly west of aircraft -> 270° left turn from 360°.
        let west = compute_cursor_vector(
            &ifr,
            &airport,
            camera,
            airport_bounds,
            map_bounds,
            point(origin.x - px(200.0), origin.y),
            TurnDirection::Shortest,
        )
        .expect("vector computed");
        assert_eq!(west.target_heading_deg, 270);
        assert_eq!(west.effective_turn, Some(PatternDirection::Left));
        assert!(west.distance_nm > 1.0);
        assert!(west.badge_text.starts_with("270° L"));

        // Cursor directly north of aircraft -> 360° aligned (no L/R indicator).
        let north = compute_cursor_vector(
            &ifr,
            &airport,
            camera,
            airport_bounds,
            map_bounds,
            point(origin.x, origin.y - px(200.0)),
            TurnDirection::Shortest,
        )
        .expect("north vector computed");
        assert_eq!(north.target_heading_deg, 360);
        assert_eq!(north.effective_turn, None);

        // Cursor on top of aircraft is within deadzone -> None.
        assert!(compute_cursor_vector(
            &ifr,
            &airport,
            camera,
            airport_bounds,
            map_bounds,
            point(origin.x + px(2.0), origin.y + px(1.0)),
            TurnDirection::Shortest,
        )
        .is_none());

        // Forced right turn from 360° to 270° reports Right.
        assert_eq!(
            effective_turn_direction(360.0, 270, TurnDirection::Right),
            Some(PatternDirection::Right)
        );
    }

    #[test]
    fn presets_match_aircraft_performance_envelopes() {
        let a320 = sample_aircraft(
            FlightRuleType::Ifr,
            GroundState::Flight,
            "A320",
            WakeTurbulenceCategory::Medium,
        );
        let c172 = sample_aircraft(
            FlightRuleType::Ifr,
            GroundState::Flight,
            "C172",
            WakeTurbulenceCategory::Light,
        );
        assert!(altitude_presets_ft(&a320).contains(&3_000));
        assert!(speed_presets_kt(&a320).contains(&180));
        assert!(!speed_presets_kt(&a320).contains(&90));
        assert!(speed_presets_kt(&c172).contains(&90));
        assert!(!speed_presets_kt(&c172).contains(&180));
    }
}
