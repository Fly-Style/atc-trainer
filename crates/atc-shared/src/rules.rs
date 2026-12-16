//! Shared typed command eligibility rules for `atc-server` and `atc-client`.
//!
//! Single owner for command acceptance/refusal predicates so the instructor UI,
//! student UI, and authoritative server enforce identical rules.

use thiserror::Error;

use crate::aircraft::{
    normalize_aviation_heading, AircraftState, LabelControlState, LandingOption, MovementMode,
    PendingTransfer, PhysicalAircraftState, RunwayClearance, StudentAircraftState,
};
use crate::ground::{AnchorCapability, GroundAnchor, GroundState};
use crate::ids::AtcCallsign;
use crate::pattern::{
    PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, PatternManeuver,
    TrafficPatternGeometry, TrafficPatternState,
};
use crate::performance::AircraftPerformance;
use crate::runway::{RunwayCatalog, RunwayDesignator};

/// Typed refusal returned by shared command rules.
///
/// The server converts `Refusal` to `AppError::BadRequest(refusal.to_string())`;
/// the client enables actions with `.is_ok()` and can surface `refusal.to_string()` as a cue.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Refusal {
    #[error("Ground command unavailable in state {0:?}")]
    GroundStateUnavailable(GroundState),
    #[error("Aircraft is already taxiing")]
    AlreadyTaxiing,
    #[error("Aircraft is on a runway roll")]
    OnRunwayRoll,
    #[error("No remaining ground route")]
    NoGroundRoute,
    #[error("Aircraft must be stationary")]
    MustBeStationary,
    #[error("Takeoff requires a stationary aircraft in TaxiOut or DepReady")]
    TakeoffRequiresReadyGroundState,
    #[error("Takeoff requires a TORA anchor or a stop-and-go on the runway")]
    TakeoffRequiresToraOrStopAndGo,
    #[error("Unknown runway designator {0}")]
    UnknownRunway(String),
    #[error("Runway {0} requires a TDZ anchor to fly a traffic pattern")]
    RunwayMissingTdz(RunwayDesignator),
    #[error("Command requires an airborne aircraft")]
    NotAirborne,
    #[error("No TDZ anchors are available for landing")]
    NoLandingRunway,
    #[error("Anchor {anchor_id} does not support {capability:?}")]
    AnchorMissingCapability {
        anchor_id: String,
        capability: AnchorCapability,
    },
    #[error("TDZ anchor {0} does not name a runway (RWY-<designator>-TDZ)")]
    AnchorNotRunwayTdz(String),
    #[error("Landing in a traffic pattern is only available on BASE-TO-FINAL")]
    PatternLandingRequiresBaseToFinal,
    #[error("Landing runway {requested} must match active traffic pattern runway {active}")]
    PatternLandingRunwayMismatch {
        requested: RunwayDesignator,
        active: String,
    },
    #[error("Go-around requires an active landing clearance or BASE-TO-FINAL in a pattern")]
    GoAroundRequiresApproachOrBaseToFinal,
    #[error("Rejected takeoff requires an aircraft in DepReady during line-up or takeoff roll")]
    RejectTakeoffRequiresTakeoffRoll,
    #[error("Traffic patterns are only available for light VFR aircraft")]
    PatternRequiresLightVfr,
    #[error("Cannot join BASE-TO-FINAL directly from the dead side of the traffic pattern")]
    BaseToFinalDeadSide,
    #[error("VFR reporting point name must not be empty")]
    EmptyVfrPoint,
    #[error("Aircraft is not in a traffic pattern")]
    NotInTrafficPattern,
    #[error("Extend {} is only available on {} in normal traffic pattern sequencing", .0.label(), .0.label())]
    ExtendPatternUnavailable(PatternLeg),
    #[error("Aircraft is already orbiting in that direction")]
    AlreadyOrbitingDirection,
    #[error("Aircraft is already flying the normal traffic pattern")]
    AlreadyNormalPattern,
    #[error("Departure heading must be finite")]
    NonFiniteHeading,
    #[error("Airborne vectoring commands require an airborne aircraft")]
    VectoringRequiresAirborne,
    #[error("Airborne vectoring commands are not available inside a VFR traffic pattern")]
    VectoringUnavailableInPattern,
    #[error("Heading {0} is out of range (expected 0..=360)")]
    HeadingOutOfRange(u16),
    #[error("Target altitude {altitude_ft} ft is outside {aircraft_type} envelope (0–{max_altitude_ft} ft)")]
    AltitudeOutOfEnvelope {
        altitude_ft: i32,
        aircraft_type: String,
        max_altitude_ft: i32,
    },
    #[error("Target speed {speed_kt} kt is outside {aircraft_type} operating envelope ({min_kt}–{max_kt} kt)")]
    SpeedOutOfEnvelope {
        speed_kt: u16,
        aircraft_type: String,
        min_kt: u16,
        max_kt: u16,
    },
    #[error("Aircraft can only be assumed when Free with no pending transfer")]
    AssumeRequiresFree,
    #[error("Aircraft can only be released when Assumed with no pending transfer")]
    ReleaseRequiresAssumed,
    #[error("Aircraft has no pending inbound transfer")]
    NoPendingInboundTransfer,
    #[error("Aircraft has no pending outbound transfer")]
    NoPendingOutboundTransfer,
    #[error("Outbound transfer requires an Assumed aircraft with no pending transfer")]
    OutboundTransferRequiresAssumed,
    #[error("Inbound transfer requires a non-Assumed aircraft with no pending transfer")]
    InboundTransferRequiresNonAssumed,
}

/// Resolved takeoff authorization returned by [`takeoff`] and [`takeoff_into_pattern`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakeoffGrant {
    pub runway: RunwayDesignator,
    pub post_stop_and_go: bool,
}

fn is_stationary(physical: &PhysicalAircraftState) -> bool {
    physical.ground_speed_kt == 0.0
        && matches!(
            physical.movement_mode,
            MovementMode::Holding | MovementMode::Parked
        )
}

// ---------------------------------------------------------------------------
// Runway operations
// ---------------------------------------------------------------------------

/// Check whether `physical` can take off from a `TORA` anchor in `runways` or after a stop-and-go.
pub fn takeoff(
    physical: &PhysicalAircraftState,
    runways: &RunwayCatalog,
) -> Result<TakeoffGrant, Refusal> {
    if !is_stationary(physical)
        || !matches!(
            physical.ground_state,
            GroundState::TaxiOut | GroundState::DepReady
        )
    {
        return Err(Refusal::TakeoffRequiresReadyGroundState);
    }

    if let Some(RunwayClearance::Landing {
        runway,
        option: LandingOption::StopAndGo,
    }) = &physical.runway_clearance
    {
        let designator = RunwayDesignator::parse(runway)
            .ok_or_else(|| Refusal::UnknownRunway(runway.clone()))?;
        return Ok(TakeoffGrant {
            runway: designator,
            post_stop_and_go: true,
        });
    }

    let runway = runways
        .takeoff_runway_at(physical.lat_deg, physical.lon_deg)
        .ok_or(Refusal::TakeoffRequiresToraOrStopAndGo)?;
    Ok(TakeoffGrant {
        runway: runway.designator,
        post_stop_and_go: false,
    })
}

/// Check whether `aircraft` can take off directly into a VFR traffic pattern.
pub fn takeoff_into_pattern(
    aircraft: &AircraftState,
    runways: &RunwayCatalog,
) -> Result<TakeoffGrant, Refusal> {
    if !aircraft.can_fly_traffic_pattern() {
        return Err(Refusal::PatternRequiresLightVfr);
    }
    let grant = takeoff(&aircraft.physical, runways)?;
    if runways.tdz(grant.runway).is_none() {
        return Err(Refusal::RunwayMissingTdz(grant.runway));
    }
    Ok(grant)
}

/// Check whether `physical` is eligible to be cleared to land on at least one runway in `runways`.
pub fn can_land_any(
    physical: &PhysicalAircraftState,
    runways: &RunwayCatalog,
) -> Result<(), Refusal> {
    if physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    if let Some(pattern) = physical.traffic_pattern.as_ref() {
        if !pattern.can_accept_landing() {
            return Err(Refusal::PatternLandingRequiresBaseToFinal);
        }
        let has_tdz = RunwayDesignator::parse(&pattern.runway)
            .and_then(|designator| runways.tdz(designator))
            .is_some();
        return if has_tdz {
            Ok(())
        } else {
            Err(Refusal::NoLandingRunway)
        };
    }
    if runways.has_any_tdz() {
        Ok(())
    } else {
        Err(Refusal::NoLandingRunway)
    }
}

/// Check whether `physical` can be cleared to land at `tdz_anchor`.
pub fn land(
    physical: &PhysicalAircraftState,
    tdz_anchor: &GroundAnchor,
) -> Result<RunwayDesignator, Refusal> {
    if physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    if !tdz_anchor.capabilities.contains(&AnchorCapability::Tdz) {
        return Err(Refusal::AnchorMissingCapability {
            anchor_id: tdz_anchor.id.as_str().to_owned(),
            capability: AnchorCapability::Tdz,
        });
    }
    let designator = RunwayDesignator::from_anchor_id(tdz_anchor.id.as_str())
        .ok_or_else(|| Refusal::AnchorNotRunwayTdz(tdz_anchor.id.as_str().to_owned()))?;
    if let Some(pattern) = physical.traffic_pattern.as_ref() {
        if !pattern.can_accept_landing() {
            return Err(Refusal::PatternLandingRequiresBaseToFinal);
        }
        if RunwayDesignator::parse(&pattern.runway) != Some(designator) {
            return Err(Refusal::PatternLandingRunwayMismatch {
                requested: designator,
                active: pattern.runway.clone(),
            });
        }
    }
    Ok(designator)
}

/// Check whether `physical` can execute a go-around.
///
/// Unified rule: requires an airborne aircraft with either an active landing clearance
/// or an established `BASE-TO-FINAL` leg inside a traffic pattern.
pub fn go_around(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    if physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    let eligible = matches!(
        physical.runway_clearance,
        Some(RunwayClearance::Landing { .. })
    ) || physical
        .traffic_pattern
        .as_ref()
        .is_some_and(TrafficPatternState::can_accept_landing);
    if eligible {
        Ok(())
    } else {
        Err(Refusal::GoAroundRequiresApproachOrBaseToFinal)
    }
}

/// Check whether `physical` can execute a rejected takeoff.
///
/// Unified rule: requires `GroundState::DepReady` during `MovementMode::Lineup` or
/// `MovementMode::TakeoffRoll`.
pub fn reject_takeoff(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    if physical.ground_state == GroundState::DepReady
        && matches!(
            physical.movement_mode,
            MovementMode::Lineup | MovementMode::TakeoffRoll
        )
    {
        Ok(())
    } else {
        Err(Refusal::RejectTakeoffRequiresTakeoffRoll)
    }
}

// ---------------------------------------------------------------------------
// VFR traffic pattern operations
// ---------------------------------------------------------------------------

/// Check whether `aircraft` can join the traffic pattern described by `geometry` using `join`.
///
/// Unified rule: rejects direct `BASE-TO-FINAL` joins from the dead side of the pattern.
pub fn join_pattern(
    aircraft: &AircraftState,
    join: &PatternJoinMode,
    geometry: &TrafficPatternGeometry,
) -> Result<(), Refusal> {
    if aircraft.physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    if !aircraft.can_fly_traffic_pattern() {
        return Err(Refusal::PatternRequiresLightVfr);
    }
    match join {
        PatternJoinMode::Direct {
            leg: PatternLeg::BaseToFinal,
        } if geometry.is_on_dead_side(aircraft.physical.lat_deg, aircraft.physical.lon_deg) => {
            Err(Refusal::BaseToFinalDeadSide)
        }
        PatternJoinMode::ViaVfrPoint { point_name, .. } if point_name.trim().is_empty() => {
            Err(Refusal::EmptyVfrPoint)
        }
        _ => Ok(()),
    }
}

/// Check whether `physical` can extend its current `UPWIND` or `DOWNWIND` pattern leg.
///
/// Unified rule: requires established normal sequencing (`maneuver == PatternManeuver::Normal`)
/// on the matching leg.
pub fn extend_pattern(
    physical: &PhysicalAircraftState,
    leg: PatternLeg,
) -> Result<(), Refusal> {
    if physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    let pattern = physical
        .traffic_pattern
        .as_ref()
        .ok_or(Refusal::NotInTrafficPattern)?;
    let supported_leg = matches!(leg, PatternLeg::Upwind | PatternLeg::Downwind);
    if supported_leg
        && pattern.leg == leg
        && pattern.joining_via.is_none()
        && !pattern.overhead_joining
        && pattern.maneuver == PatternManeuver::Normal
    {
        Ok(())
    } else {
        Err(Refusal::ExtendPatternUnavailable(leg))
    }
}

/// Check whether `physical` (already inside a traffic pattern) can start an orbit in `direction`.
pub fn orbit_in_pattern(
    physical: &PhysicalAircraftState,
    direction: PatternDirection,
) -> Result<(), Refusal> {
    if physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    let pattern = physical
        .traffic_pattern
        .as_ref()
        .ok_or(Refusal::NotInTrafficPattern)?;
    let already_same = matches!(
        (direction, pattern.maneuver),
        (PatternDirection::Left, PatternManeuver::OrbitLeft)
            | (PatternDirection::Right, PatternManeuver::OrbitRight)
    );
    if already_same {
        Err(Refusal::AlreadyOrbitingDirection)
    } else {
        Ok(())
    }
}

/// Check whether `aircraft` can initiate a left or right 360° orbit (inside or outside a pattern).
pub fn orbit_pattern(
    aircraft: &AircraftState,
    direction: PatternDirection,
) -> Result<(), Refusal> {
    if aircraft.physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    if aircraft.physical.traffic_pattern.is_some() {
        return orbit_in_pattern(&aircraft.physical, direction);
    }
    vector(aircraft).map(|_| ())
}

/// Check whether `physical` can resume normal traffic pattern sequencing and return the leg
/// it transitions onto.
pub fn resume_pattern(physical: &PhysicalAircraftState) -> Result<PatternLeg, Refusal> {
    if physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    let pattern = physical
        .traffic_pattern
        .as_ref()
        .ok_or(Refusal::NotInTrafficPattern)?;
    match pattern.maneuver {
        PatternManeuver::Normal => Err(Refusal::AlreadyNormalPattern),
        PatternManeuver::ExtendedUpwind => Ok(PatternLeg::Crosswind),
        PatternManeuver::ExtendedDownwind => Ok(PatternLeg::BaseToFinal),
        PatternManeuver::OrbitLeft | PatternManeuver::OrbitRight => Ok(pattern.leg),
    }
}

/// Check whether `physical` can depart its active traffic pattern via `departure`.
pub fn depart_pattern(
    physical: &PhysicalAircraftState,
    departure: &PatternDeparture,
) -> Result<(), Refusal> {
    if physical.ground_state != GroundState::Flight {
        return Err(Refusal::NotAirborne);
    }
    if physical.traffic_pattern.is_none() {
        return Err(Refusal::NotInTrafficPattern);
    }
    match departure {
        PatternDeparture::Heading { heading_deg } if !heading_deg.is_finite() => {
            Err(Refusal::NonFiniteHeading)
        }
        PatternDeparture::ViaVfrPoint { point_name } if point_name.trim().is_empty() => {
            Err(Refusal::EmptyVfrPoint)
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Airborne vectoring
// ---------------------------------------------------------------------------

/// Check whether `aircraft` is eligible for airborne vectoring commands and return its performance.
pub fn vector(aircraft: &AircraftState) -> Result<AircraftPerformance, Refusal> {
    if aircraft.physical.ground_state != GroundState::Flight
        || aircraft.physical.movement_mode != MovementMode::Airborne
    {
        return Err(Refusal::VectoringRequiresAirborne);
    }
    if aircraft.physical.traffic_pattern.is_some() {
        return Err(Refusal::VectoringUnavailableInPattern);
    }
    Ok(AircraftPerformance::for_model(aircraft.model()))
}

/// Validate a commanded heading (`0..=360`) for a vectorable aircraft, returning normalized `1..=360`.
pub fn assign_heading(
    aircraft: &AircraftState,
    heading_deg: u16,
) -> Result<(AircraftPerformance, u16), Refusal> {
    let performance = vector(aircraft)?;
    let normalized =
        normalize_aviation_heading(heading_deg).ok_or(Refusal::HeadingOutOfRange(heading_deg))?;
    Ok((performance, normalized))
}

/// Validate a commanded field-relative altitude against the aircraft's performance ceiling.
pub fn assign_altitude(
    aircraft: &AircraftState,
    altitude_ft: i32,
) -> Result<AircraftPerformance, Refusal> {
    let performance = vector(aircraft)?;
    let max_altitude_ft = performance.max_altitude_i32();
    if altitude_ft < 0 || altitude_ft > max_altitude_ft {
        return Err(Refusal::AltitudeOutOfEnvelope {
            altitude_ft,
            aircraft_type: aircraft.aircraft_type.clone(),
            max_altitude_ft,
        });
    }
    Ok(performance)
}

/// Validate an optional commanded TAS against the aircraft's operating speed envelope.
pub fn assign_speed(
    aircraft: &AircraftState,
    speed_kt: Option<u16>,
) -> Result<AircraftPerformance, Refusal> {
    let performance = vector(aircraft)?;
    if let Some(speed_kt) = speed_kt {
        let (min_kt, max_kt) = performance.speed_envelope_kt();
        if speed_kt < min_kt || speed_kt > max_kt {
            return Err(Refusal::SpeedOutOfEnvelope {
                speed_kt,
                aircraft_type: aircraft.aircraft_type.clone(),
                min_kt,
                max_kt,
            });
        }
    }
    Ok(performance)
}

// ---------------------------------------------------------------------------
// Ground movement operations
// ---------------------------------------------------------------------------

pub fn mark_clearance_received(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    if physical.ground_state == GroundState::New {
        Ok(())
    } else {
        Err(Refusal::GroundStateUnavailable(physical.ground_state))
    }
}

pub fn start_pushback(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    if physical.ground_state == GroundState::Cleared {
        Ok(())
    } else {
        Err(Refusal::GroundStateUnavailable(physical.ground_state))
    }
}

pub fn approve_startup(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    let state = physical.ground_state;
    if state == GroundState::Cleared
        || (state == GroundState::Pushback
            && physical.active_pushback.is_none()
            && physical.ground_speed_kt == 0.0)
    {
        Ok(())
    } else {
        Err(Refusal::GroundStateUnavailable(state))
    }
}

pub fn set_ground_route(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    if matches!(
        physical.ground_state,
        GroundState::Startup | GroundState::Arrived | GroundState::TaxiOut | GroundState::TaxiIn
    ) {
        Ok(())
    } else {
        Err(Refusal::GroundStateUnavailable(physical.ground_state))
    }
}

/// Check whether `physical` can start or resume taxiing, returning the resulting [`GroundState`].
pub fn move_ground(physical: &PhysicalAircraftState) -> Result<GroundState, Refusal> {
    let state = physical.ground_state;
    if !matches!(
        state,
        GroundState::Startup | GroundState::Arrived | GroundState::TaxiOut | GroundState::TaxiIn
    ) {
        return Err(Refusal::GroundStateUnavailable(state));
    }
    if physical.movement_mode == MovementMode::Taxiing {
        return Err(Refusal::AlreadyTaxiing);
    }
    if matches!(
        physical.movement_mode,
        MovementMode::Lineup | MovementMode::TakeoffRoll | MovementMode::LandingRoll
    ) {
        return Err(Refusal::OnRunwayRoll);
    }
    let has_route = if matches!(state, GroundState::Startup | GroundState::Arrived) {
        !physical.draft_ground_route.is_empty()
    } else {
        !physical.active_ground_route.is_empty()
    };
    if !has_route {
        return Err(Refusal::NoGroundRoute);
    }
    Ok(if matches!(state, GroundState::Startup | GroundState::TaxiOut) {
        GroundState::TaxiOut
    } else {
        GroundState::TaxiIn
    })
}

pub fn stop_ground(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    if matches!(
        physical.ground_state,
        GroundState::TaxiOut | GroundState::TaxiIn
    ) {
        Ok(())
    } else {
        Err(Refusal::GroundStateUnavailable(physical.ground_state))
    }
}

pub fn mark_dep_ready(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    if physical.ground_state != GroundState::TaxiOut {
        return Err(Refusal::GroundStateUnavailable(physical.ground_state));
    }
    if !is_stationary(physical) {
        return Err(Refusal::MustBeStationary);
    }
    Ok(())
}

pub fn mark_shutdown(physical: &PhysicalAircraftState) -> Result<(), Refusal> {
    if physical.ground_state != GroundState::TaxiIn {
        return Err(Refusal::GroundStateUnavailable(physical.ground_state));
    }
    if !is_stationary(physical) {
        return Err(Refusal::MustBeStationary);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Control transfers
// ---------------------------------------------------------------------------

pub fn assume_aircraft(student: &StudentAircraftState) -> Result<(), Refusal> {
    if student.label_control == LabelControlState::Free && student.pending_transfer.is_none() {
        Ok(())
    } else {
        Err(Refusal::AssumeRequiresFree)
    }
}

pub fn release_aircraft(student: &StudentAircraftState) -> Result<(), Refusal> {
    if student.label_control == LabelControlState::Assumed && student.pending_transfer.is_none() {
        Ok(())
    } else {
        Err(Refusal::ReleaseRequiresAssumed)
    }
}

pub fn require_pending_inbound(student: &StudentAircraftState) -> Result<&AtcCallsign, Refusal> {
    match student.pending_transfer.as_ref() {
        Some(PendingTransfer::Inbound { from_position }) => Ok(from_position),
        _ => Err(Refusal::NoPendingInboundTransfer),
    }
}

pub fn require_pending_outbound(student: &StudentAircraftState) -> Result<&AtcCallsign, Refusal> {
    match student.pending_transfer.as_ref() {
        Some(PendingTransfer::Outbound { to_position }) => Ok(to_position),
        _ => Err(Refusal::NoPendingOutboundTransfer),
    }
}

pub fn initiate_outbound_transfer(student: &StudentAircraftState) -> Result<(), Refusal> {
    if student.label_control == LabelControlState::Assumed && student.pending_transfer.is_none() {
        Ok(())
    } else {
        Err(Refusal::OutboundTransferRequiresAssumed)
    }
}

pub fn initiate_inbound_transfer(student: &StudentAircraftState) -> Result<(), Refusal> {
    if student.label_control != LabelControlState::Assumed && student.pending_transfer.is_none() {
        Ok(())
    } else {
        Err(Refusal::InboundTransferRequiresNonAssumed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aircraft::{
        AircraftOrigin, FlightPlan, FlightRuleType, SquawkMode, WakeTurbulenceCategory,
    };
    use crate::ground::AnchorSpeedClass;
    use crate::ids::AircraftId;
    use crate::pattern::{
        TrafficPatternDefinition, DEFAULT_BASE_EXTENSION_NM, DEFAULT_DOWNWIND_OFFSET_NM,
        DEFAULT_PATTERN_HEIGHT_FT, DEFAULT_UPWIND_EXTENSION_NM,
    };

    fn sample_vfr_aircraft(
        ground_state: GroundState,
        movement_mode: MovementMode,
        lat_deg: f64,
        lon_deg: f64,
    ) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "UR-ABC".into(),
            aircraft_type: "C172".into(),
            wake_turbulence: WakeTurbulenceCategory::Light,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Vfr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "UKBB".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(2_500),
                route: String::new(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                altitude_ft: if ground_state == GroundState::Flight {
                    1_000.0
                } else {
                    0.0
                },
                ground_speed_kt: if ground_state == GroundState::Flight {
                    90.0
                } else {
                    0.0
                },
                air_speed_kt: (ground_state == GroundState::Flight).then_some(90.0),
                movement_mode,
                squawk_mode: SquawkMode::Charlie,
                squawk_code: Some("7000".into()),
                ground_state,
                ..PhysicalAircraftState::parked_at(lat_deg, lon_deg, 360.0)
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    fn ukbb_36l_catalog() -> RunwayCatalog {
        let anchor = |id: &str, lat_deg: f64, lon_deg: f64, caps: &[AnchorCapability]| GroundAnchor {
            id: id.into(),
            lat_deg,
            lon_deg,
            speed_class: AnchorSpeedClass::Main,
            capabilities: caps.to_vec(),
        };
        use AnchorCapability::{Taxi, Tdz, Tora};
        RunwayCatalog::from_anchors(&[
            anchor("RWY-36L-TORA", 50.321_247_5, 30.879_337_5, &[Taxi, Tora]),
            anchor("RWY-36L-TDZ", 50.324_584_2, 30.879_592_4, &[Tdz]),
            anchor("RWY-18R-TDZ", 50.348_259_5, 30.881_309_3, &[Tdz]),
            anchor("RWY-18R-TORA", 50.351_713_9, 30.881_580_6, &[Taxi, Tora]),
        ])
    }

    #[test]
    fn go_around_requires_landing_clearance_or_established_base_to_final() {
        let mut ac = sample_vfr_aircraft(GroundState::Flight, MovementMode::Airborne, 50.3, 30.88);
        assert_eq!(
            go_around(&ac.physical),
            Err(Refusal::GoAroundRequiresApproachOrBaseToFinal)
        );

        ac.physical.runway_clearance = Some(RunwayClearance::Takeoff {
            runway: "36L".into(),
        });
        assert_eq!(
            go_around(&ac.physical),
            Err(Refusal::GoAroundRequiresApproachOrBaseToFinal)
        );

        ac.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36L".into(),
            option: LandingOption::FullStop,
        });
        assert_eq!(go_around(&ac.physical), Ok(()));

        ac.physical.runway_clearance = None;
        ac.physical.traffic_pattern = Some(TrafficPatternState {
            runway: "36L".into(),
            direction: PatternDirection::Left,
            leg: PatternLeg::Downwind,
            maneuver: PatternManeuver::Normal,
            joining_via: None,
            overhead_joining: false,
        });
        assert_eq!(
            go_around(&ac.physical),
            Err(Refusal::GoAroundRequiresApproachOrBaseToFinal)
        );

        ac.physical.traffic_pattern.as_mut().unwrap().leg = PatternLeg::BaseToFinal;
        assert_eq!(go_around(&ac.physical), Ok(()));
    }

    #[test]
    fn reject_takeoff_requires_dep_ready_in_lineup_or_takeoff_roll() {
        let mut ac = sample_vfr_aircraft(GroundState::TaxiOut, MovementMode::Holding, 50.32, 30.88);
        assert_eq!(
            reject_takeoff(&ac.physical),
            Err(Refusal::RejectTakeoffRequiresTakeoffRoll)
        );

        ac.physical.ground_state = GroundState::DepReady;
        assert_eq!(
            reject_takeoff(&ac.physical),
            Err(Refusal::RejectTakeoffRequiresTakeoffRoll)
        );

        ac.physical.movement_mode = MovementMode::Lineup;
        assert_eq!(reject_takeoff(&ac.physical), Ok(()));

        ac.physical.movement_mode = MovementMode::TakeoffRoll;
        assert_eq!(reject_takeoff(&ac.physical), Ok(()));
    }

    #[test]
    fn join_base_to_final_rejects_dead_side_and_allows_live_side() {
        let catalog = ukbb_36l_catalog();
        let published = [TrafficPatternDefinition {
            runway: "36L".into(),
            direction: PatternDirection::Left,
            pattern_altitude_ft: DEFAULT_PATTERN_HEIGHT_FT,
            downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
            upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
            base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
        }];
        let geom = TrafficPatternGeometry::resolve_from_catalog(&catalog, &published, "36L", None)
            .unwrap();

        // East of northbound 36L left-hand circuit is the dead side.
        let (dead_lat, dead_lon) = geom.from_local(geom.base_turn_along_m, -geom.downwind_offset_m);
        let dead_ac = sample_vfr_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            dead_lat,
            dead_lon,
        );
        assert_eq!(
            join_pattern(
                &dead_ac,
                &PatternJoinMode::Direct {
                    leg: PatternLeg::BaseToFinal,
                },
                &geom,
            ),
            Err(Refusal::BaseToFinalDeadSide)
        );
        // Joining downwind or overhead from the dead side remains permitted.
        assert_eq!(
            join_pattern(
                &dead_ac,
                &PatternJoinMode::Direct {
                    leg: PatternLeg::Downwind,
                },
                &geom,
            ),
            Ok(())
        );
        assert_eq!(join_pattern(&dead_ac, &PatternJoinMode::Overhead, &geom), Ok(()));

        // West of northbound 36L left-hand circuit is the live side.
        let (live_lat, live_lon) = geom.from_local(geom.base_turn_along_m, geom.downwind_offset_m);
        let live_ac = sample_vfr_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            live_lat,
            live_lon,
        );
        assert_eq!(
            join_pattern(
                &live_ac,
                &PatternJoinMode::Direct {
                    leg: PatternLeg::BaseToFinal,
                },
                &geom,
            ),
            Ok(())
        );
    }

    #[test]
    fn extend_pattern_requires_normal_maneuver_on_matching_leg() {
        let mut ac = sample_vfr_aircraft(GroundState::Flight, MovementMode::Airborne, 50.33, 30.86);
        ac.physical.traffic_pattern = Some(TrafficPatternState {
            runway: "36L".into(),
            direction: PatternDirection::Left,
            leg: PatternLeg::Upwind,
            maneuver: PatternManeuver::Normal,
            joining_via: None,
            overhead_joining: false,
        });
        assert_eq!(extend_pattern(&ac.physical, PatternLeg::Upwind), Ok(()));
        assert_eq!(
            extend_pattern(&ac.physical, PatternLeg::Downwind),
            Err(Refusal::ExtendPatternUnavailable(PatternLeg::Downwind))
        );

        // Already extending upwind is refused (stricter unified rule).
        ac.physical.traffic_pattern.as_mut().unwrap().maneuver = PatternManeuver::ExtendedUpwind;
        assert_eq!(
            extend_pattern(&ac.physical, PatternLeg::Upwind),
            Err(Refusal::ExtendPatternUnavailable(PatternLeg::Upwind))
        );

        // Already extending downwind is refused (stricter unified rule).
        let pat = ac.physical.traffic_pattern.as_mut().unwrap();
        pat.leg = PatternLeg::Downwind;
        pat.maneuver = PatternManeuver::ExtendedDownwind;
        assert_eq!(
            extend_pattern(&ac.physical, PatternLeg::Downwind),
            Err(Refusal::ExtendPatternUnavailable(PatternLeg::Downwind))
        );
    }
}
