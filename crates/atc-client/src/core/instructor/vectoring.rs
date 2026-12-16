use atc_shared::{
    aircraft::{aviation_heading, normalize_aviation_heading, AircraftState, TurnDirection},
    geo::{clockwise_angle_deg, METRES_PER_NM},
    pattern::PatternDirection,
    performance::AircraftPerformance,
    protocol::TrainerCommand,
    rules,
};
use gpui::{point, px, Bounds, Pixels, Point, SharedString};
use thiserror::Error;

use crate::{
    core::{
        map::camera::{project_map_point, viewport, MapBounds, SectorCamera},
        role::{AirborneEditor, InstructorInteraction, InteractionMode},
    },
    sector::Airport,
};

use super::action::{ActionOffer, AircraftAction};

/// Minimum screen distance (px) from the aircraft before rendering a live heading vector.
const MIN_VECTOR_DISTANCE_PX: f64 = 8.0;
/// Minimum angular delta (degrees) before showing a Left/Right turn indicator in Auto mode.
const MIN_TURN_INDICATOR_DEG: f64 = 2.5;

/// Quick-preset submenu currently expanded in the airborne context menu.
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
    /// Held `Ctrl` while an airborne vectorable aircraft was selected; releasing `Ctrl` cancels.
    ControlHold,
    /// Clicked `Vector Heading…` in the context menu or `Vector` in `AIRCRAFT CONTROL`.
    Manual,
}

/// Typed validation errors for instructor inline heading, altitude, and speed inputs.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VectorInputError {
    #[error("Enter a heading between 001 and 360")]
    InvalidHeading,
    #[error("Enter 0–{max_altitude_ft} ft or FL")]
    InvalidAltitude { max_altitude_ft: i32 },
    #[error("Altitude must be 0–{max_altitude_ft} ft")]
    AltitudeOutOfRange { max_altitude_ft: i32 },
    #[error("Enter {min_kt}–{max_kt} kt")]
    InvalidSpeed { min_kt: u16, max_kt: u16 },
    #[error("Speed must be {min_kt}–{max_kt} kt")]
    SpeedOutOfRange { min_kt: u16, max_kt: u16 },
}

/// Outcome of submitting the active inline airborne editor input.
#[derive(Debug)]
pub(crate) enum AirborneSubmitOutcome {
    Ignored,
    InvalidHint,
    DispatchCommand(TrainerCommand),
}

/// Pure view-model for the live solid-orange heading vector painted on the radar canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorOverlayModel {
    pub origin: Point<Pixels>,
    pub cursor: Point<Pixels>,
    pub current_heading_deg: f32,
    pub target_heading_deg: u16,
    pub effective_turn: Option<PatternDirection>,
    /// Signed arc sweep in degrees (`+` right/CW, `-` left/CCW) when an arc should be drawn.
    pub turn_sweep_deg: Option<f32>,
    /// Local overlay origin (clamped inside the map viewport) for the readout badge.
    pub badge_position: Point<Pixels>,
    pub badge_text: SharedString,
}

/// Feature-owned airborne vectoring offers shared by the instructor menu and control panel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VectoringOffers {
    pub altitude_presets: Vec<ActionOffer>,
    pub speed_presets: Vec<ActionOffer>,
    pub resume_normal_speed: ActionOffer,
    pub orbit_left: ActionOffer,
    pub orbit_right: ActionOffer,
}

/// Returns `true` when an aircraft is eligible for instructor airborne vectoring commands.
///
/// Airborne aircraft outside a VFR traffic pattern are vectorable, IFR and VFR alike.
#[must_use]
pub fn is_vectorable(aircraft: &AircraftState) -> bool {
    rules::vector(aircraft).is_ok()
}

/// Computes feature-owned airborne vectoring offers for `aircraft`, or `None` when not vectorable.
#[must_use]
pub(crate) fn offers(aircraft: &AircraftState) -> Option<VectoringOffers> {
    if !is_vectorable(aircraft) {
        return None;
    }
    let altitude_presets = altitude_presets_ft(aircraft)
        .into_iter()
        .map(|alt| ActionOffer::enabled(AircraftAction::AssignAltitude(alt)))
        .collect();
    let speed_presets = speed_presets_kt(aircraft)
        .into_iter()
        .map(|spd| ActionOffer::enabled(AircraftAction::AssignSpeed(Some(spd))))
        .collect();
    let orbit_offer = |direction| ActionOffer {
        action: AircraftAction::OrbitPattern(direction),
        enabled: rules::orbit_pattern(aircraft, direction).is_ok(),
        reason: None,
    };
    Some(VectoringOffers {
        altitude_presets,
        speed_presets,
        resume_normal_speed: ActionOffer::enabled(AircraftAction::AssignSpeed(None)),
        orbit_left: orbit_offer(PatternDirection::Left),
        orbit_right: orbit_offer(PatternDirection::Right),
    })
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
    let cw = clockwise_angle_deg(current, target);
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
    if !is_vectorable(aircraft) {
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
    let turn_sweep_deg = effective_turn.and_then(|turn_dir| {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "angular sweep in degrees (-360..=360) fits comfortably in f32"
        )]
        let cw = clockwise_angle_deg(
            f64::from(aircraft.physical.heading_deg),
            f64::from(target_heading_deg % 360),
        ) as f32;
        let sweep = match turn_dir {
            PatternDirection::Right => cw,
            PatternDirection::Left => cw - 360.0,
        };
        (sweep.abs() >= 3.0).then_some(sweep)
    });
    let badge_text = format!("{target_heading_deg:03}°{turn_tag} · {distance_nm:.1}NM").into();
    let local_x = f32::from(cursor.x - map_bounds.origin.x);
    let local_y = f32::from(cursor.y - map_bounds.origin.y);
    let max_x = (f32::from(map_bounds.size.width) - 136.0).max(4.0);
    let badge_position = point(
        px((local_x - 62.0).clamp(4.0, max_x)),
        px((local_y - 36.0).max(4.0)),
    );

    Some(VectorOverlayModel {
        origin,
        cursor,
        current_heading_deg: aircraft.physical.heading_deg,
        target_heading_deg,
        effective_turn,
        turn_sweep_deg,
        badge_position,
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

/// Compact quick-preset altitudes (ft MSL) for the airborne context menu.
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

/// Returns the aircraft's current heading rounded to `1..=360`.
#[must_use]
pub fn current_heading_u16(aircraft: &AircraftState) -> u16 {
    aviation_heading(f64::from(aircraft.physical.heading_deg))
}

/// Returns the aircraft's current altitude rounded to the nearest 100 ft (or `0` when non-finite).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "sanitized finite altitude_ft is bounded well within i32"
)]
pub fn current_altitude_ft(aircraft: &AircraftState) -> i32 {
    if aircraft.physical.altitude_ft.is_finite() {
        (aircraft.physical.altitude_ft.max(0.0) / 100.0).round() as i32 * 100
    } else {
        0
    }
}

/// Returns the aircraft's current ground speed clamped into its operating speed envelope
/// (falling back to `min_kt` when non-finite).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "sanitized ground_speed_kt clamped into u16 operating envelope"
)]
pub fn current_speed_kt(aircraft: &AircraftState) -> u16 {
    let (min_kt, max_kt) = AircraftPerformance::for_model(aircraft.model()).speed_envelope_kt();
    if aircraft.physical.ground_speed_kt.is_finite() {
        (aircraft.physical.ground_speed_kt.max(0.0).round() as u16).clamp(min_kt, max_kt)
    } else {
        min_kt
    }
}

/// Computes the initial value and placeholder text for opening an inline airborne editor on `field`.
#[must_use]
pub(crate) fn airborne_input_spec(
    field: AirborneEditField,
    aircraft: &AircraftState,
) -> (String, &'static str) {
    let targets = aircraft.physical.airborne_targets;
    match field {
        AirborneEditField::Heading => {
            let hdg = targets
                .and_then(|t| t.heading_deg)
                .unwrap_or_else(|| current_heading_u16(aircraft));
            (format!("{hdg:03}"), "001–360")
        }
        AirborneEditField::Altitude => {
            let alt = targets
                .and_then(|t| t.altitude_ft)
                .unwrap_or_else(|| current_altitude_ft(aircraft));
            (alt.to_string(), "ft or FL050")
        }
        AirborneEditField::Speed => {
            let spd = targets
                .and_then(|t| t.speed_kt)
                .unwrap_or_else(|| current_speed_kt(aircraft));
            (spd.to_string(), "kt TAS")
        }
    }
}

/// Parses an instructor heading input (`0..=360`, normalized to `1..=360`).
///
/// # Errors
///
/// Returns [`VectorInputError::InvalidHeading`] if `raw` is not an integer in `0..=360`.
pub fn parse_heading_input(raw: &str) -> Result<u16, VectorInputError> {
    let trimmed = raw.trim().trim_end_matches('°');
    let parsed: u16 = trimmed
        .parse()
        .map_err(|_| VectorInputError::InvalidHeading)?;
    normalize_aviation_heading(parsed).ok_or(VectorInputError::InvalidHeading)
}

/// Parses an instructor altitude input in feet (`3000`) or flight level (`FL050`, `F050`, `FL50`).
///
/// # Errors
///
/// Returns [`VectorInputError::InvalidAltitude`] or [`VectorInputError::AltitudeOutOfRange`].
pub fn parse_altitude_input(raw: &str, max_altitude_ft: i32) -> Result<i32, VectorInputError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VectorInputError::InvalidAltitude { max_altitude_ft });
    }
    let upper = trimmed.to_ascii_uppercase();
    let feet = if let Some(fl) = upper.strip_prefix("FL").or_else(|| upper.strip_prefix('F')) {
        let level: i32 = fl
            .trim()
            .parse()
            .map_err(|_| VectorInputError::InvalidAltitude { max_altitude_ft })?;
        level
            .checked_mul(100)
            .ok_or(VectorInputError::AltitudeOutOfRange { max_altitude_ft })?
    } else {
        let digits = upper.strip_suffix("FT").unwrap_or(&upper).trim();
        digits
            .parse::<i32>()
            .map_err(|_| VectorInputError::InvalidAltitude { max_altitude_ft })?
    };
    if feet < 0 || feet > max_altitude_ft {
        return Err(VectorInputError::AltitudeOutOfRange { max_altitude_ft });
    }
    Ok(feet)
}

/// Parses an instructor TAS input and validates it against `performance.speed_envelope_kt()`.
///
/// # Errors
///
/// Returns [`VectorInputError::InvalidSpeed`] or [`VectorInputError::SpeedOutOfRange`].
pub fn parse_speed_input(
    raw: &str,
    performance: AircraftPerformance,
) -> Result<u16, VectorInputError> {
    let (min_kt, max_kt) = performance.speed_envelope_kt();
    let upper = raw.trim().to_ascii_uppercase();
    let digits = upper.strip_suffix("KT").unwrap_or(&upper).trim();
    let speed: u16 = digits
        .parse()
        .map_err(|_| VectorInputError::InvalidSpeed { min_kt, max_kt })?;
    if speed < min_kt || speed > max_kt {
        return Err(VectorInputError::SpeedOutOfRange { min_kt, max_kt });
    }
    Ok(speed)
}

/// Builds `TrainerCommand::AssignHeading` if `aircraft` is vectorable and `heading_deg` is valid.
#[must_use]
pub fn build_assign_heading_command(
    aircraft: &AircraftState,
    heading_deg: u16,
    turn_direction: TurnDirection,
) -> Option<TrainerCommand> {
    let (_, normalized) = rules::assign_heading(aircraft, heading_deg).ok()?;
    Some(TrainerCommand::AssignHeading {
        aircraft_id: aircraft.aircraft_id.clone(),
        heading_deg: normalized,
        turn_direction,
    })
}

/// Builds `TrainerCommand::AssignAltitude` if `aircraft` is vectorable and within ceiling.
#[must_use]
pub fn build_assign_altitude_command(
    aircraft: &AircraftState,
    altitude_ft: i32,
) -> Option<TrainerCommand> {
    rules::assign_altitude(aircraft, altitude_ft).ok()?;
    Some(TrainerCommand::AssignAltitude {
        aircraft_id: aircraft.aircraft_id.clone(),
        altitude_ft,
    })
}

/// Builds `TrainerCommand::AssignSpeed` if `aircraft` is vectorable and within speed envelope
/// (or `None` to resume normal phase speed).
#[must_use]
pub fn build_assign_speed_command(
    aircraft: &AircraftState,
    speed_kt: Option<u16>,
) -> Option<TrainerCommand> {
    rules::assign_speed(aircraft, speed_kt).ok()?;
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

impl InstructorInteraction {
    /// Starts interactive heading vectoring from any entry point (panel button, Ctrl-hold, or
    /// context menu), ensuring open inline airborne editors and menus are cleanly dismissed.
    pub(crate) fn start_vector(
        &mut self,
        aircraft: Option<&AircraftState>,
        trigger: VectorTrigger,
    ) -> bool {
        if !aircraft.is_some_and(is_vectorable) {
            return false;
        }
        match trigger {
            VectorTrigger::ControlHold => {
                if self.mode != InteractionMode::Idle
                    || self.menu.is_some()
                    || self.airborne_editor.is_some()
                {
                    return false;
                }
            }
            VectorTrigger::Manual => {
                self.airborne_editor = None;
                self.dismiss_menu();
            }
        }
        self.mode = InteractionMode::VectorHeading { trigger };
        true
    }

    /// Cancels interactive heading vectoring regardless of trigger.
    pub(crate) fn stop_vector(&mut self) -> bool {
        if self.vector_trigger().is_none() {
            return false;
        }
        self.mode = InteractionMode::Idle;
        true
    }

    /// Cancels `ControlHold` vectoring when the `Ctrl` key is released.
    pub(crate) fn stop_ctrl_hold_vector(&mut self) -> bool {
        if self.vector_trigger() != Some(VectorTrigger::ControlHold) {
            return false;
        }
        self.mode = InteractionMode::Idle;
        true
    }

    /// Updates the forced turn preference (`Left` / `Shortest` / `Right`).
    pub(crate) fn set_vector_turn_direction(&mut self, direction: TurnDirection) -> bool {
        if self.vector_turn_direction == direction {
            return false;
        }
        self.vector_turn_direction = direction;
        true
    }

    /// Updates the last known map cursor position and returns whether vectoring needs a repaint.
    pub(crate) fn update_vector_cursor(&mut self, cursor: Option<Point<Pixels>>) -> bool {
        if self.vector_cursor == cursor {
            return false;
        }
        self.vector_cursor = cursor;
        self.vector_trigger().is_some()
    }

    /// Commits a map click during interactive heading vectoring into `TrainerCommand::AssignHeading`.
    #[must_use]
    pub(crate) fn commit_vector(
        &mut self,
        aircraft: Option<&AircraftState>,
        airport: Option<&Airport>,
        camera: SectorCamera,
        airport_bounds: Option<MapBounds>,
        map_bounds: Bounds<Pixels>,
        cursor: Point<Pixels>,
    ) -> Option<TrainerCommand> {
        self.vector_trigger()?;
        self.vector_cursor = Some(cursor);
        let overlay = compute_cursor_vector(
            aircraft?,
            airport?,
            camera,
            airport_bounds?,
            map_bounds,
            cursor,
            self.vector_turn_direction,
        )?;
        let command = build_assign_heading_command(
            aircraft?,
            overlay.target_heading_deg,
            self.vector_turn_direction,
        )?;
        self.mode = InteractionMode::Idle;
        Some(command)
    }

    /// Opens an inline airborne numeric editor for `field`, cancelling any active vectoring mode.
    pub(crate) fn open_airborne_editor(
        &mut self,
        aircraft: Option<&AircraftState>,
        field: AirborneEditField,
    ) -> bool {
        if !aircraft.is_some_and(is_vectorable) {
            return false;
        }
        self.stop_vector();
        self.airborne_editor = Some(AirborneEditor::new(field));
        true
    }

    /// Dismisses the active inline airborne editor along with any validation hint.
    pub(crate) fn dismiss_airborne_editor(&mut self) -> bool {
        self.airborne_editor.take().is_some()
    }

    /// Validates and submits the active inline airborne editor input.
    pub(crate) fn submit_airborne_input(
        &mut self,
        aircraft: Option<&AircraftState>,
        raw: &str,
    ) -> AirborneSubmitOutcome {
        let Some(field) = self.airborne_editor.as_ref().map(|editor| editor.field) else {
            return AirborneSubmitOutcome::Ignored;
        };
        let Some(aircraft) = aircraft.filter(|ac| is_vectorable(ac)) else {
            return AirborneSubmitOutcome::Ignored;
        };
        let perf = AircraftPerformance::for_model(aircraft.model());
        let result = match field {
            AirborneEditField::Heading => parse_heading_input(raw)
                .map_err(|err| err.to_string())
                .and_then(|hdg| {
                    build_assign_heading_command(aircraft, hdg, self.vector_turn_direction)
                        .ok_or_else(|| "Heading out of range".to_owned())
                }),
            AirborneEditField::Altitude => parse_altitude_input(raw, perf.max_altitude_i32())
                .map_err(|err| err.to_string())
                .and_then(|alt| {
                    build_assign_altitude_command(aircraft, alt)
                        .ok_or_else(|| "Altitude out of range".to_owned())
                }),
            AirborneEditField::Speed => parse_speed_input(raw, perf)
                .map_err(|err| err.to_string())
                .and_then(|spd| {
                    build_assign_speed_command(aircraft, Some(spd))
                        .ok_or_else(|| "Speed out of range".to_owned())
                }),
        };
        match result {
            Ok(command) => {
                self.airborne_editor = None;
                AirborneSubmitOutcome::DispatchCommand(command)
            }
            Err(hint) => {
                if let Some(editor) = self.airborne_editor.as_mut() {
                    editor.hint = Some(hint.into());
                }
                AirborneSubmitOutcome::InvalidHint
            }
        }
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
        build_assign_speed_command, compute_cursor_vector, current_speed_kt,
        effective_turn_direction, is_vectorable, parse_altitude_input, parse_heading_input,
        parse_speed_input, round_heading_to_5, speed_presets_kt, step_aviation_heading,
        AirborneEditField, VectorInputError, VectorTrigger,
    };
    use crate::{
        core::{
            map::camera::{MapBounds, SectorCamera},
            role::{InstructorInteraction, InteractionMode},
        },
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
                altitude_ft: if airborne { 2_500.0 } else { 0.0 },
                ground_speed_kt: if airborne { 180.0 } else { 0.0 },
                air_speed_kt: airborne.then_some(180.0),
                movement_mode: if airborne {
                    MovementMode::Airborne
                } else {
                    MovementMode::Holding
                },
                squawk_mode: SquawkMode::Charlie,
                squawk_code: Some("1000".into()),
                ground_state,
                ..PhysicalAircraftState::parked_at(50.345, 30.895, 360.0)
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
    fn eligibility_and_command_builders_allow_only_airborne_aircraft() {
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

        assert!(is_vectorable(&ifr_air));
        assert!(is_vectorable(&vfr_air));
        assert!(!is_vectorable(&ifr_gnd));

        assert!(build_assign_heading_command(&vfr_air, 270, TurnDirection::Shortest).is_some());
        assert!(build_assign_altitude_command(&vfr_air, 2_000).is_some());
        assert!(build_assign_speed_command(&vfr_air, Some(100)).is_some());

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
    fn parses_heading_altitude_and_speed_inputs_with_typed_errors() {
        assert_eq!(parse_heading_input("0"), Ok(360));
        assert_eq!(parse_heading_input("275°"), Ok(275));
        assert_eq!(
            parse_heading_input("361"),
            Err(VectorInputError::InvalidHeading)
        );

        assert_eq!(parse_altitude_input("3000", 39_000), Ok(3_000));
        assert_eq!(parse_altitude_input("FL050", 39_000), Ok(5_000));
        assert_eq!(parse_altitude_input("f60", 39_000), Ok(6_000));
        assert_eq!(
            parse_altitude_input("45000", 39_000),
            Err(VectorInputError::AltitudeOutOfRange {
                max_altitude_ft: 39_000
            })
        );

        assert_eq!(parse_speed_input("180", A320_PERFORMANCE), Ok(180));
        assert_eq!(parse_speed_input("210kt", A320_PERFORMANCE), Ok(210));
        let (min_kt, max_kt) = A320_PERFORMANCE.speed_envelope_kt();
        assert_eq!(
            parse_speed_input("100", A320_PERFORMANCE),
            Err(VectorInputError::SpeedOutOfRange { min_kt, max_kt })
        );
        assert_eq!(
            parse_speed_input("500", A320_PERFORMANCE),
            Err(VectorInputError::SpeedOutOfRange { min_kt, max_kt })
        );
    }

    #[test]
    fn current_speed_falls_back_to_envelope_minimum_when_non_finite() {
        let mut a320 = sample_aircraft(
            FlightRuleType::Ifr,
            GroundState::Flight,
            "A320",
            WakeTurbulenceCategory::Medium,
        );
        a320.physical.ground_speed_kt = f32::NAN;
        assert_eq!(
            current_speed_kt(&a320),
            A320_PERFORMANCE.speed_envelope_kt().0
        );
    }

    #[test]
    fn start_vector_manual_closes_airborne_editor_and_menu() {
        let a320 = sample_aircraft(
            FlightRuleType::Ifr,
            GroundState::Flight,
            "A320",
            WakeTurbulenceCategory::Medium,
        );
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(a320.aircraft_id.clone()),
            ..Default::default()
        };
        assert!(interaction.open_airborne_editor(Some(&a320), AirborneEditField::Speed));
        interaction.open_menu(point(px(100.0), px(100.0)));
        assert!(interaction.start_vector(Some(&a320), VectorTrigger::Manual));
        assert_eq!(
            interaction.mode,
            InteractionMode::VectorHeading {
                trigger: VectorTrigger::Manual,
            }
        );
        assert!(interaction.airborne_editor.is_none());
        assert!(interaction.menu.is_none());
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
        let distance_label = west
            .badge_text
            .strip_prefix("270° L · ")
            .and_then(|rest| rest.strip_suffix("NM"))
            .expect("badge format");
        assert!(distance_label.parse::<f32>().unwrap() > 1.0);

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
