use atc_shared::{aircraft::AircraftState, ground::GroundState, role::StudentPositionType};

use super::role::ClientRole;

/// Pluggable role/position visibility rule shared by the map canvas and DEP/ARR lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AircraftVisibilityPolicy {
    /// Instructors always see all aircraft (surface and airborne).
    All,
    /// Delivery / Ground (`DEL` / `GND`): shows surface traffic and hides airborne
    /// `GroundState::Flight` aircraft on both the map canvas and DEP/ARR lists.
    SurfaceOnly,
    /// Tower (`TWR`): shows both surface and airborne traffic (extensible hook for
    /// future Phases 6–8 aerodrome/approach/area visibility rules).
    Tower,
}

impl AircraftVisibilityPolicy {
    #[must_use]
    pub const fn all() -> Self {
        Self::All
    }

    #[must_use]
    pub const fn surface() -> Self {
        Self::SurfaceOnly
    }

    #[must_use]
    pub const fn tower() -> Self {
        Self::Tower
    }

    #[must_use]
    pub const fn for_position_type(position_type: StudentPositionType) -> Self {
        match position_type {
            StudentPositionType::Del | StudentPositionType::Gnd => Self::SurfaceOnly,
            StudentPositionType::Twr => Self::Tower,
        }
    }

    #[must_use]
    pub const fn for_role(role: &ClientRole, position_type: Option<StudentPositionType>) -> Self {
        match role {
            ClientRole::Instructor(_) => Self::All,
            ClientRole::Student(_) => match position_type {
                Some(kind) => Self::for_position_type(kind),
                None => Self::SurfaceOnly,
            },
        }
    }

    /// Returns whether `aircraft` is visible under this role/position policy.
    #[must_use]
    pub const fn is_visible(self, aircraft: &AircraftState) -> bool {
        match self {
            Self::All | Self::Tower => true,
            Self::SurfaceOnly => !matches!(aircraft.physical.ground_state, GroundState::Flight),
        }
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, MovementMode,
            PhysicalAircraftState, SquawkMode, StudentAircraftState, WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
        role::StudentPositionType,
    };

    use super::AircraftVisibilityPolicy;
    use crate::core::role::{ClientRole, InstructorRoleState, StudentRoleState};

    fn sample_aircraft(ground_state: GroundState) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "TST101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "ZZAA".into(),
                destination_airfield: "ZZBB".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: "FIX1 L984 FIX2".into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg: 0.0,
                lon_deg: 0.0,
                heading_deg: 0.0,
                altitude_ft: if ground_state == GroundState::Flight {
                    3_500.0
                } else {
                    420.0
                },
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                movement_mode: MovementMode::Parked,
                squawk_mode: SquawkMode::Standby,
                squawk_code: None,
                stand_label: None,
                ground_state,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    #[test]
    fn for_role_selects_expected_policy_for_instructor_ground_and_tower() {
        let instructor = ClientRole::Instructor(InstructorRoleState::default());
        let student = ClientRole::Student(StudentRoleState::JoinForm);

        assert_eq!(
            AircraftVisibilityPolicy::for_role(&instructor, Some(StudentPositionType::Gnd)),
            AircraftVisibilityPolicy::All
        );
        assert_eq!(
            AircraftVisibilityPolicy::for_role(&student, Some(StudentPositionType::Del)),
            AircraftVisibilityPolicy::SurfaceOnly
        );
        assert_eq!(
            AircraftVisibilityPolicy::for_role(&student, Some(StudentPositionType::Gnd)),
            AircraftVisibilityPolicy::SurfaceOnly
        );
        assert_eq!(
            AircraftVisibilityPolicy::for_role(&student, None),
            AircraftVisibilityPolicy::SurfaceOnly
        );
        assert_eq!(
            AircraftVisibilityPolicy::for_role(&student, Some(StudentPositionType::Twr)),
            AircraftVisibilityPolicy::Tower
        );
    }

    #[test]
    fn instructor_and_tower_policies_show_surface_and_airborne_aircraft() {
        for policy in [
            AircraftVisibilityPolicy::all(),
            AircraftVisibilityPolicy::tower(),
        ] {
            for state in [
                GroundState::New,
                GroundState::Cleared,
                GroundState::Pushback,
                GroundState::Startup,
                GroundState::TaxiOut,
                GroundState::DepReady,
                GroundState::Arrived,
                GroundState::TaxiIn,
                GroundState::Shutdown,
                GroundState::Flight,
            ] {
                let aircraft = sample_aircraft(state);
                assert!(
                    policy.is_visible(&aircraft),
                    "{policy:?} should show {state:?}"
                );
            }
        }
    }

    #[test]
    fn surface_policy_hides_only_airborne_flight_aircraft() {
        let policy = AircraftVisibilityPolicy::surface();

        for state in [
            GroundState::New,
            GroundState::Cleared,
            GroundState::Pushback,
            GroundState::Startup,
            GroundState::TaxiOut,
            GroundState::DepReady,
            GroundState::Arrived,
            GroundState::TaxiIn,
            GroundState::Shutdown,
        ] {
            let aircraft = sample_aircraft(state);
            assert!(
                policy.is_visible(&aircraft),
                "surface policy should show {state:?}"
            );
        }

        let airborne = sample_aircraft(GroundState::Flight);
        assert!(!policy.is_visible(&airborne));
    }
}
