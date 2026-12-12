use atc_shared::{aircraft::AircraftState, ground::GroundState, role::StudentPositionType};

use super::role::ClientRole;

/// Horizontal limit of the `TWR` aerodrome visibility envelope.
pub const TOWER_RANGE_NM: f64 = 15.0;
/// Altitude limit of the `TWR` aerodrome visibility envelope.
pub const TOWER_CEILING_FT: f32 = 5_000.0;

/// Pluggable role/position visibility rule shared by the map canvas and DEP/ARR lists.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AircraftVisibilityPolicy {
    /// Instructors always see all aircraft (surface and airborne).
    All,
    /// Delivery / Ground (`DEL` / `GND`): shows surface traffic and hides airborne
    /// `GroundState::Flight` aircraft on both the map canvas and DEP/ARR lists.
    SurfaceOnly,
    /// Tower (`TWR`): shows surface and airborne traffic within [`TOWER_RANGE_NM`] of the
    /// aerodrome reference and at or below [`TOWER_CEILING_FT`].
    Tower {
        /// `[lon_deg, lat_deg]` of the aerodrome. Without it, only the altitude limit applies.
        aerodrome_lon_lat: Option<[f64; 2]>,
    },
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
    pub const fn tower(aerodrome_lon_lat: Option<[f64; 2]>) -> Self {
        Self::Tower { aerodrome_lon_lat }
    }

    #[must_use]
    pub const fn for_position_type(
        position_type: StudentPositionType,
        aerodrome_lon_lat: Option<[f64; 2]>,
    ) -> Self {
        match position_type {
            StudentPositionType::Del | StudentPositionType::Gnd => Self::SurfaceOnly,
            StudentPositionType::Twr => Self::tower(aerodrome_lon_lat),
        }
    }

    #[must_use]
    pub const fn for_role(
        role: &ClientRole,
        position_type: Option<StudentPositionType>,
        aerodrome_lon_lat: Option<[f64; 2]>,
    ) -> Self {
        match role {
            ClientRole::Instructor(_) => Self::All,
            ClientRole::Student(_) => match position_type {
                Some(kind) => Self::for_position_type(kind, aerodrome_lon_lat),
                None => Self::SurfaceOnly,
            },
        }
    }

    /// Returns whether `aircraft` is visible under this role/position policy.
    #[must_use]
    pub fn is_visible(self, aircraft: &AircraftState) -> bool {
        match self {
            Self::All => true,
            Self::SurfaceOnly => !matches!(aircraft.physical.ground_state, GroundState::Flight),
            Self::Tower { aerodrome_lon_lat } => {
                let physical = &aircraft.physical;
                physical.altitude_ft <= TOWER_CEILING_FT
                    && aerodrome_lon_lat.is_none_or(|aerodrome| {
                        distance_nm(aerodrome, [physical.lon_deg, physical.lat_deg])
                            <= TOWER_RANGE_NM
                    })
            }
        }
    }
}

// Local flat-earth distance: accurate to well under 0.1 NM at aerodrome range.
fn distance_nm([from_lon, from_lat]: [f64; 2], [to_lon, to_lat]: [f64; 2]) -> f64 {
    let east = ((to_lon - from_lon + 180.0).rem_euclid(360.0) - 180.0)
        * from_lat.midpoint(to_lat).to_radians().cos();
    (to_lat - from_lat).hypot(east) * 60.0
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
    use crate::core::role::{ClientRole, StudentRoleState};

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
                vertical_speed_fpm: 0.0,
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

    #[test]
    fn for_role_selects_expected_policy_for_instructor_ground_and_tower() {
        let instructor = ClientRole::Instructor(Box::default());
        let student = ClientRole::Student(StudentRoleState::JoinForm);
        let aerodrome = Some([30.0, 50.0]);

        assert_eq!(
            AircraftVisibilityPolicy::for_role(&instructor, Some(StudentPositionType::Twr), aerodrome),
            AircraftVisibilityPolicy::All
        );
        assert_eq!(
            AircraftVisibilityPolicy::for_role(&student, Some(StudentPositionType::Del), aerodrome),
            AircraftVisibilityPolicy::SurfaceOnly
        );
        assert_eq!(
            AircraftVisibilityPolicy::for_role(&student, Some(StudentPositionType::Gnd), aerodrome),
            AircraftVisibilityPolicy::SurfaceOnly
        );
        assert_eq!(
            AircraftVisibilityPolicy::for_role(&student, None, aerodrome),
            AircraftVisibilityPolicy::SurfaceOnly
        );
        assert_eq!(
            AircraftVisibilityPolicy::for_role(&student, Some(StudentPositionType::Twr), aerodrome),
            AircraftVisibilityPolicy::Tower {
                aerodrome_lon_lat: aerodrome
            }
        );
    }

    #[test]
    fn instructor_and_tower_policies_show_surface_and_airborne_aircraft_near_the_aerodrome() {
        for policy in [
            AircraftVisibilityPolicy::all(),
            AircraftVisibilityPolicy::tower(Some([0.0, 0.0])),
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

    fn aircraft_at(lat_deg: f64, lon_deg: f64, altitude_ft: f32) -> AircraftState {
        let mut aircraft = sample_aircraft(GroundState::Flight);
        aircraft.physical.lat_deg = lat_deg;
        aircraft.physical.lon_deg = lon_deg;
        aircraft.physical.altitude_ft = altitude_ft;
        aircraft
    }

    #[test]
    fn tower_policy_shows_traffic_inside_the_15_nm_and_5000_ft_aerodrome_envelope() {
        // One minute of latitude is one nautical mile.
        let aerodrome = [30.0, 50.0];
        let tower = AircraftVisibilityPolicy::tower(Some(aerodrome));
        let surface = AircraftVisibilityPolicy::surface();
        let all = AircraftVisibilityPolicy::all();

        let inside = aircraft_at(50.0 + 14.9 / 60.0, 30.0, 5_000.0);
        let too_far = aircraft_at(50.0 + 15.1 / 60.0, 30.0, 2_000.0);
        let too_high = aircraft_at(50.0, 30.0, 5_001.0);
        let east_inside = aircraft_at(50.0, 30.0 + 14.9 / 60.0 / 50.0_f64.to_radians().cos(), 1_500.0);
        let east_too_far =
            aircraft_at(50.0, 30.0 + 15.1 / 60.0 / 50.0_f64.to_radians().cos(), 1_500.0);

        assert!(tower.is_visible(&inside));
        assert!(tower.is_visible(&east_inside));
        assert!(!tower.is_visible(&too_far));
        assert!(!tower.is_visible(&east_too_far));
        assert!(!tower.is_visible(&too_high));
        for aircraft in [&inside, &too_far, &too_high, &east_too_far] {
            assert!(all.is_visible(aircraft));
            assert!(!surface.is_visible(aircraft));
        }
    }

    #[test]
    fn tower_policy_without_an_aerodrome_reference_filters_only_by_altitude() {
        let tower = AircraftVisibilityPolicy::tower(None);
        assert!(tower.is_visible(&aircraft_at(0.0, 0.0, 4_900.0)));
        assert!(!tower.is_visible(&aircraft_at(0.0, 0.0, 6_000.0)));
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
