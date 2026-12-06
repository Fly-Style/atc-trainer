use std::borrow::Cow;

use atc_shared::{
    aircraft::{
        AircraftState, FlightRuleType, LabelControlState, StudentStatus, WakeTurbulenceCategory,
    },
    ground::GroundState,
    ids::AircraftId,
};

use crate::sector::{self, Airport, SidProcedure};

use super::visibility::AircraftVisibilityPolicy;

/// Header filter pill for Departure and Arrival lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListFilter {
    #[default]
    All,
    Mine,
}

/// Which operational traffic list(s) a visible aircraft belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListBucket {
    Departure,
    Arrival,
    Both,
    None,
}

/// Validation status of an aircraft's assigned SID against `Airport.sids`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidMatch {
    /// VFR flight — no SID applies.
    Vfr,
    /// Assigned SID matches a published procedure for `assigned_runway`.
    Valid,
    /// Assigned SID does not exist for `assigned_runway` even though `Airport.sids`
    /// publishes procedures for that runway (highlights in coral).
    Mismatch,
    /// Sector has no `.sid` data for the runway, or runway/SID is not yet assigned.
    Unverified,
}

/// Pure view-model row for the compact Departures overlay list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepartureRow {
    pub aircraft_id: AircraftId,
    pub callsign: String,
    pub aircraft_type: String,
    pub ades: String,
    pub assigned_runway: Option<String>,
    pub assigned_sid: Option<String>,
    pub climb_label: Cow<'static, str>,
    pub assigned_squawk: Option<String>,
    pub wake: WakeTurbulenceCategory,
    pub flight_rules: FlightRuleType,
    pub sid_match: SidMatch,
    pub status: StudentStatus,
    pub label_control: LabelControlState,
    pub selected: bool,
}

/// Pure view-model row for the compact Arrivals overlay list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrivalRow {
    pub aircraft_id: AircraftId,
    pub callsign: String,
    pub aircraft_type: String,
    pub assigned_runway: Option<String>,
    pub assigned_squawk: Option<String>,
    pub wake: WakeTurbulenceCategory,
    pub flight_rules: FlightRuleType,
    pub status: StudentStatus,
    pub label_control: LabelControlState,
    pub selected: bool,
}

/// Projected Departure and Arrival lists after visibility and header filtering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrafficListsProjection {
    pub departures: Vec<DepartureRow>,
    pub arrivals: Vec<ArrivalRow>,
    /// Visible departures before `dep_filter` (`ALL`/`MINE`) is applied.
    pub total_departures: usize,
    /// Visible arrivals before `arr_filter` (`ALL`/`MINE`) is applied.
    pub total_arrivals: usize,
}

#[must_use]
pub const fn flight_rule_code(flight_rules: FlightRuleType) -> &'static str {
    match flight_rules {
        FlightRuleType::Ifr => "I",
        FlightRuleType::Vfr => "V",
    }
}

/// Classifies an aircraft into Departures, Arrivals, Both (local flight), or None (overflight).
#[must_use]
pub fn classify_list_bucket(aircraft: &AircraftState, airport: &Airport) -> ListBucket {
    match aircraft.physical.ground_state {
        GroundState::New
        | GroundState::Cleared
        | GroundState::Pushback
        | GroundState::Startup
        | GroundState::TaxiOut
        | GroundState::DepReady => ListBucket::Departure,
        GroundState::Arrived | GroundState::TaxiIn | GroundState::Shutdown => ListBucket::Arrival,
        GroundState::Flight => {
            let is_dep = matches_airport_icao(airport, &aircraft.flight_plan.departure_airfield);
            let is_arr = matches_airport_icao(airport, &aircraft.flight_plan.destination_airfield);
            match (is_dep, is_arr) {
                (true, true) => ListBucket::Both,
                (true, false) => ListBucket::Departure,
                (false, true) => ListBucket::Arrival,
                (false, false) => ListBucket::None,
            }
        }
    }
}

/// Evaluates whether an aircraft's assigned SID matches `airport_sids` for its assigned runway.
#[must_use]
pub fn sid_status(aircraft: &AircraftState, airport_sids: &[SidProcedure]) -> SidMatch {
    if aircraft.flight_plan.flight_rules == FlightRuleType::Vfr {
        return SidMatch::Vfr;
    }
    let Some(assigned_sid) = trimmed_non_empty(aircraft.student.assigned_sid.as_deref()) else {
        return SidMatch::Unverified;
    };
    let Some(assigned_runway) = trimmed_non_empty(aircraft.student.assigned_runway.as_deref())
    else {
        return SidMatch::Unverified;
    };
    let mut runway_has_sids = false;
    for sid in airport_sids {
        if sid.runway.eq_ignore_ascii_case(assigned_runway) {
            runway_has_sids = true;
            if sid.name.eq_ignore_ascii_case(assigned_sid) {
                return SidMatch::Valid;
            }
        }
    }
    if runway_has_sids {
        SidMatch::Mismatch
    } else {
        SidMatch::Unverified
    }
}

/// Returns candidate SIDs filtered by `runway_filter` (or all airport SIDs if `runway_filter`
/// contains no non-empty runways), floating SIDs whose `exit_fix` matches the first route fix
/// to the top in stable order.
#[must_use]
pub fn candidate_sids<'a, S: AsRef<str>>(
    runway_filter: &[S],
    route: &str,
    airport_sids: &'a [SidProcedure],
) -> Vec<&'a SidProcedure> {
    let has_runway_filter = runway_filter
        .iter()
        .any(|runway| !runway.as_ref().trim().is_empty());
    let mut candidates: Vec<&'a SidProcedure> = airport_sids
        .iter()
        .filter(|sid| {
            !has_runway_filter
                || runway_filter.iter().any(|runway| {
                    let runway = runway.as_ref().trim();
                    !runway.is_empty() && sid.runway.eq_ignore_ascii_case(runway)
                })
        })
        .collect();

    if let Some(first_fix) = first_route_fix(route) {
        candidates.sort_by_key(|sid| {
            sid.exit_fix.is_empty() || !sid.exit_fix.eq_ignore_ascii_case(first_fix)
        });
    }
    candidates
}

/// Formats an assigned initial climb altitude for the compact `CLMB` column
/// (`5000` -> `A50`, `10000` -> `FL100`, VFR or unset -> `---`).
#[must_use]
pub fn format_climb_altitude(
    altitude_ft: Option<i32>,
    flight_rules: FlightRuleType,
) -> Cow<'static, str> {
    if flight_rules == FlightRuleType::Vfr {
        return Cow::Borrowed("---");
    }
    let Some(alt) = altitude_ft.filter(|&alt| alt > 0) else {
        return Cow::Borrowed("---");
    };
    if alt >= 10_000 {
        Cow::Owned(format!("FL{}", alt / 100))
    } else if alt >= 100 {
        Cow::Owned(format!("A{:02}", alt / 100))
    } else {
        Cow::Owned(format!("{alt}ft"))
    }
}

/// Builds Departure and Arrival list projections applying airport matching,
/// [`AircraftVisibilityPolicy`], `GroundState` bucketing, and `ALL`/`MINE` filtering.
#[must_use]
pub fn build_lists(
    required_airport: Option<&str>,
    viewed_airport: &Airport,
    aircraft: &[AircraftState],
    visibility: AircraftVisibilityPolicy,
    dep_filter: ListFilter,
    arr_filter: ListFilter,
    selected_aircraft: Option<&AircraftId>,
) -> TrafficListsProjection {
    if !required_airport.is_none_or(|icao| sector::matches_icao(viewed_airport, icao)) {
        return TrafficListsProjection::default();
    }

    let mut projection = TrafficListsProjection::default();
    for entry in aircraft {
        if !visibility.is_visible(entry) {
            continue;
        }
        let bucket = classify_list_bucket(entry, viewed_airport);
        let selected = selected_aircraft.is_some_and(|id| id == &entry.aircraft_id);

        if matches!(bucket, ListBucket::Departure | ListBucket::Both) {
            projection.total_departures += 1;
            if matches_filter(entry, dep_filter) {
                projection.departures.push(DepartureRow {
                    aircraft_id: entry.aircraft_id.clone(),
                    callsign: entry.callsign.clone(),
                    aircraft_type: entry.aircraft_type.clone(),
                    ades: entry.flight_plan.destination_airfield.trim().to_owned(),
                    assigned_runway: trimmed_owned(entry.student.assigned_runway.as_deref()),
                    assigned_sid: trimmed_owned(entry.student.assigned_sid.as_deref()),
                    climb_label: format_climb_altitude(
                        entry.student.assigned_altitude_ft,
                        entry.flight_plan.flight_rules,
                    ),
                    assigned_squawk: trimmed_owned(entry.student.assigned_squawk.as_deref()),
                    wake: entry.wake_turbulence,
                    flight_rules: entry.flight_plan.flight_rules,
                    sid_match: sid_status(entry, &viewed_airport.sids),
                    status: entry.student.status,
                    label_control: entry.student.label_control,
                    selected,
                });
            }
        }

        if matches!(bucket, ListBucket::Arrival | ListBucket::Both) {
            projection.total_arrivals += 1;
            if matches_filter(entry, arr_filter) {
                projection.arrivals.push(ArrivalRow {
                    aircraft_id: entry.aircraft_id.clone(),
                    callsign: entry.callsign.clone(),
                    aircraft_type: entry.aircraft_type.clone(),
                    assigned_runway: trimmed_owned(entry.student.assigned_runway.as_deref()),
                    assigned_squawk: trimmed_owned(entry.student.assigned_squawk.as_deref()),
                    wake: entry.wake_turbulence,
                    flight_rules: entry.flight_plan.flight_rules,
                    status: entry.student.status,
                    label_control: entry.student.label_control,
                    selected,
                });
            }
        }
    }
    projection
}

fn matches_airport_icao(airport: &Airport, icao: &str) -> bool {
    let trimmed = icao.trim();
    !trimmed.is_empty() && sector::matches_icao(airport, trimmed)
}

const fn matches_filter(aircraft: &AircraftState, filter: ListFilter) -> bool {
    match filter {
        ListFilter::All => true,
        // Pending transfers will also satisfy Mine once transfer state lands in Story 1/3.
        ListFilter::Mine => matches!(aircraft.student.label_control, LabelControlState::Assumed),
    }
}

fn first_route_fix(route: &str) -> Option<&str> {
    let mut tokens = route.split_whitespace();
    let first = tokens.next()?;
    let candidate = if first.eq_ignore_ascii_case("DCT") {
        tokens.next()?
    } else {
        first
    };
    let fix = candidate.split('/').next().unwrap_or(candidate).trim();
    (!fix.is_empty()).then_some(fix)
}

fn trimmed_non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

fn trimmed_owned(value: Option<&str>) -> Option<String> {
    trimmed_non_empty(value).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
            MovementMode, PhysicalAircraftState, SquawkMode, StudentAircraftState, StudentStatus,
            WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
    };

    use super::{
        build_lists, candidate_sids, classify_list_bucket, flight_rule_code, format_climb_altitude,
        sid_status, ListBucket, ListFilter, SidMatch,
    };
    use crate::{
        core::visibility::AircraftVisibilityPolicy,
        sector::{self, Airport, Sector, SidProcedure},
    };

    fn test_sector_with_sids() -> Sector {
        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("TEST.isc");
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        fs::write(&manifest, "[GEO]\nF;zzaa.geo\n").unwrap();
        fs::write(
            include.join("zzaa.geo"),
            "50.00;10.00;50.01;10.00;RUNWAY;\n",
        )
        .unwrap();
        fs::write(
            include.join("zzaa.sid"),
            concat!(
                "ZZAA;36R;BASO1R;BASOR;BASOR;\n",
                "ZZAA;36R;KAFE1R;KAFEL;KAFEL;\n",
                "ZZAA;36R;BASO1C;BASOR;BASOR;\n",
                "ZZAA;36L;BASO1S;BASOR;BASOR;\n",
                "ZZAA;18L;BASO1A;BASOR;BASOR;\n",
            ),
        )
        .unwrap();
        sector::load(&manifest).unwrap()
    }

    fn make_aircraft(
        id: &str,
        callsign: &str,
        ground_state: GroundState,
        adep: &str,
        ades: &str,
        lat_deg: f64,
        lon_deg: f64,
    ) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new(id),
            origin: AircraftOrigin::Scenario,
            callsign: callsign.into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: adep.into(),
                destination_airfield: ades.into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: "BASOR L984 SUI".into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg,
                lon_deg,
                heading_deg: 0.0,
                altitude_ft: if ground_state == GroundState::Flight {
                    2_500.0
                } else {
                    400.0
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
    fn classifies_every_ground_state_and_airborne_flight_plan_into_dep_or_arr() {
        let mut sector = test_sector_with_sids();
        let airport: &mut Airport = &mut sector.airports[0];
        airport.id = "ZZAA_LAYOUT".into();

        for state in [
            GroundState::New,
            GroundState::Cleared,
            GroundState::Pushback,
            GroundState::Startup,
            GroundState::TaxiOut,
            GroundState::DepReady,
        ] {
            let aircraft = make_aircraft("dep", "DEP1", state, "XXXX", "YYYY", 50.0, 10.0);
            assert_eq!(
                classify_list_bucket(&aircraft, airport),
                ListBucket::Departure
            );
        }

        for state in [
            GroundState::Arrived,
            GroundState::TaxiIn,
            GroundState::Shutdown,
        ] {
            let aircraft = make_aircraft("arr", "ARR1", state, "XXXX", "YYYY", 50.0, 10.0);
            assert_eq!(
                classify_list_bucket(&aircraft, airport),
                ListBucket::Arrival
            );
        }

        let airborne_dep = make_aircraft(
            "f1",
            "FLT1",
            GroundState::Flight,
            "zzaa",
            "EDDF",
            50.0,
            10.0,
        );
        assert_eq!(
            classify_list_bucket(&airborne_dep, airport),
            ListBucket::Departure
        );

        let airborne_arr = make_aircraft(
            "f2",
            "FLT2",
            GroundState::Flight,
            "EDDF",
            "ZZAA",
            50.0,
            10.0,
        );
        assert_eq!(
            classify_list_bucket(&airborne_arr, airport),
            ListBucket::Arrival
        );

        let airborne_local = make_aircraft(
            "f3",
            "FLT3",
            GroundState::Flight,
            "ZZAA",
            "ZZAA",
            50.0,
            10.0,
        );
        assert_eq!(
            classify_list_bucket(&airborne_local, airport),
            ListBucket::Both
        );

        let overflight = make_aircraft(
            "f4",
            "FLT4",
            GroundState::Flight,
            "EGLL",
            "EPWA",
            50.0,
            10.0,
        );
        assert_eq!(classify_list_bucket(&overflight, airport), ListBucket::None);
    }

    #[test]
    fn build_lists_applies_visibility_policy_and_airport_filter() {
        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];

        let dep_ground = make_aircraft(
            "ac_1",
            "DEP101",
            GroundState::TaxiOut,
            "ZZAA",
            "EGLL",
            50.0,
            10.0,
        );
        let arr_ground = make_aircraft(
            "ac_2",
            "ARR202",
            GroundState::Arrived,
            "EPWA",
            "ZZAA",
            50.0,
            10.0,
        );
        let dep_flight = make_aircraft(
            "ac_3",
            "FLT303",
            GroundState::Flight,
            "ZZAA",
            "EDDF",
            50.0,
            10.0,
        );
        let arr_flight = make_aircraft(
            "ac_4",
            "FLT404",
            GroundState::Flight,
            "EDDF",
            "ZZAA",
            50.0,
            10.0,
        );
        let aircraft = [dep_ground, arr_ground, dep_flight, arr_flight];

        // Ground student hides airborne Flight aircraft from both DEP and ARR lists.
        let ground_lists = build_lists(
            Some("ZZAA"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::surface(),
            ListFilter::All,
            ListFilter::All,
            None,
        );
        assert_eq!(ground_lists.total_departures, 1);
        assert_eq!(ground_lists.departures.len(), 1);
        assert_eq!(ground_lists.departures[0].callsign, "DEP101");
        assert_eq!(ground_lists.total_arrivals, 1);
        assert_eq!(ground_lists.arrivals.len(), 1);
        assert_eq!(ground_lists.arrivals[0].callsign, "ARR202");

        // Instructor and Tower see both ground and airborne traffic in their respective lists.
        for policy in [
            AircraftVisibilityPolicy::all(),
            AircraftVisibilityPolicy::tower(),
        ] {
            let lists = build_lists(
                Some("ZZAA"),
                airport,
                &aircraft,
                policy,
                ListFilter::All,
                ListFilter::All,
                None,
            );
            assert_eq!(lists.total_departures, 2);
            assert_eq!(lists.departures.len(), 2);
            assert_eq!(lists.total_arrivals, 2);
            assert_eq!(lists.arrivals.len(), 2);
        }

        // Wrong airport produces empty lists.
        let mismatched = build_lists(
            Some("OTHER"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
            ListFilter::All,
            ListFilter::All,
            None,
        );
        assert!(mismatched.departures.is_empty());
        assert!(mismatched.arrivals.is_empty());
        assert_eq!(mismatched.total_departures, 0);
        assert_eq!(mismatched.total_arrivals, 0);
    }

    #[test]
    fn build_lists_applies_all_and_mine_filters_independently_while_preserving_totals() {
        let sector = test_sector_with_sids();
        let airport = &sector.airports[0];

        let mut dep_assumed = make_aircraft(
            "ac_1",
            "DEP1",
            GroundState::Cleared,
            "ZZAA",
            "EGLL",
            50.0,
            10.0,
        );
        dep_assumed.student.label_control = LabelControlState::Assumed;
        dep_assumed.student.status = StudentStatus::Cleared;
        dep_assumed.student.assigned_runway = Some("36R".into());
        dep_assumed.student.assigned_sid = Some("BASO1R".into());
        dep_assumed.student.assigned_altitude_ft = Some(5_000);
        dep_assumed.student.assigned_squawk = Some("4123".into());

        let dep_free = make_aircraft("ac_2", "DEP2", GroundState::New, "ZZAA", "EDDF", 50.0, 10.0);

        let mut arr_transferred = make_aircraft(
            "ac_3",
            "ARR1",
            GroundState::TaxiIn,
            "EPWA",
            "ZZAA",
            50.0,
            10.0,
        );
        arr_transferred.student.label_control = LabelControlState::Transferred;

        let mut arr_assumed = make_aircraft(
            "ac_4",
            "ARR2",
            GroundState::Arrived,
            "EGLL",
            "ZZAA",
            50.0,
            10.0,
        );
        arr_assumed.student.label_control = LabelControlState::Assumed;

        let aircraft = [dep_assumed, dep_free, arr_transferred, arr_assumed];
        let selected = AircraftId::new("ac_1");

        let lists = build_lists(
            Some("ZZAA"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::surface(),
            ListFilter::Mine,
            ListFilter::All,
            Some(&selected),
        );

        assert_eq!(lists.total_departures, 2);
        assert_eq!(lists.departures.len(), 1);
        let dep = &lists.departures[0];
        assert_eq!(dep.callsign, "DEP1");
        assert!(dep.selected);
        assert_eq!(dep.sid_match, SidMatch::Valid);
        assert_eq!(dep.climb_label, "A50");
        assert_eq!(dep.assigned_squawk.as_deref(), Some("4123"));
        assert_eq!(flight_rule_code(dep.flight_rules), "I");

        assert_eq!(lists.total_arrivals, 2);
        assert_eq!(lists.arrivals.len(), 2);

        let arr_mine = build_lists(
            Some("ZZAA"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::surface(),
            ListFilter::All,
            ListFilter::Mine,
            None,
        );
        assert_eq!(arr_mine.total_arrivals, 2);
        assert_eq!(arr_mine.arrivals.len(), 1);
        assert_eq!(arr_mine.arrivals[0].callsign, "ARR2");
    }

    #[test]
    fn sid_status_detects_vfr_valid_mismatch_and_unverified_states() {
        let sector = test_sector_with_sids();
        let sids = &sector.airports[0].sids;

        let mut aircraft =
            make_aircraft("ac_1", "TST1", GroundState::New, "ZZAA", "EGLL", 50.0, 10.0);
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Unverified);

        aircraft.student.assigned_runway = Some("36R".into());
        aircraft.student.assigned_sid = Some("baso1r".into());
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Valid);

        // Switching runway to 18L makes 36R SID BASO1R a coral mismatch.
        aircraft.student.assigned_runway = Some("18L".into());
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Mismatch);

        // Runway with no published SIDs or empty sector .sid stays Unverified.
        aircraft.student.assigned_runway = Some("09".into());
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Unverified);
        aircraft.student.assigned_runway = Some("36R".into());
        assert_eq!(sid_status(&aircraft, &[]), SidMatch::Unverified);

        // VFR flights always report SidMatch::Vfr regardless of marks.
        aircraft.flight_plan.flight_rules = FlightRuleType::Vfr;
        assert_eq!(sid_status(&aircraft, sids), SidMatch::Vfr);
        assert_eq!(flight_rule_code(FlightRuleType::Vfr), "V");
    }

    #[test]
    fn candidate_sids_filters_by_runways_and_prioritizes_first_route_exit_fix() {
        let sector = test_sector_with_sids();
        let sids = &sector.airports[0].sids;

        let single_rwy = candidate_sids(&["36R"], "KAFEL L984 SUI", sids);
        let names: Vec<_> = single_rwy.iter().map(|sid| sid.name.as_str()).collect();
        assert_eq!(names, vec!["KAFE1R", "BASO1R", "BASO1C"]);

        // Multi-runway active DEP union with DCT + speed/level modifier on first fix.
        let multi_rwy = candidate_sids(&["36R", "36L"], "DCT basor/N0450F360 L984", sids);
        let multi_names: Vec<_> = multi_rwy.iter().map(|sid| sid.name.as_str()).collect();
        assert_eq!(multi_names, vec!["BASO1R", "BASO1C", "BASO1S", "KAFE1R"]);

        // Empty runway filter falls back to all airport SIDs, still ranking exit-fix matches first.
        let empty_filter: [&str; 0] = [];
        let all_ranked = candidate_sids(&empty_filter, "KAFEL", sids);
        assert_eq!(all_ranked.len(), sids.len());
        assert_eq!(all_ranked[0].name, "KAFE1R");

        // No route match preserves file order deterministically.
        let custom_sids = vec![
            SidProcedure {
                runway: "08".into(),
                name: "ALPHA1A".into(),
                exit_fix: "ALPHA".into(),
            },
            SidProcedure {
                runway: "08".into(),
                name: "BRAVO1A".into(),
                exit_fix: "BRAVO".into(),
            },
        ];
        let unmatched = candidate_sids(&["08"], "DCT", &custom_sids);
        assert_eq!(unmatched[0].name, "ALPHA1A");
        assert_eq!(unmatched[1].name, "BRAVO1A");
    }

    #[test]
    fn format_climb_altitude_formats_altitudes_flight_levels_and_vfr_placeholders() {
        assert_eq!(
            format_climb_altitude(Some(5_000), FlightRuleType::Ifr),
            "A50"
        );
        assert_eq!(
            format_climb_altitude(Some(4_000), FlightRuleType::Ifr),
            "A40"
        );
        assert_eq!(format_climb_altitude(Some(900), FlightRuleType::Ifr), "A09");
        assert_eq!(
            format_climb_altitude(Some(10_000), FlightRuleType::Ifr),
            "FL100"
        );
        assert_eq!(
            format_climb_altitude(Some(36_000), FlightRuleType::Ifr),
            "FL360"
        );
        assert_eq!(
            format_climb_altitude(Some(5_000), FlightRuleType::Vfr),
            "---"
        );
        assert_eq!(format_climb_altitude(None, FlightRuleType::Ifr), "---");
        assert_eq!(format_climb_altitude(Some(0), FlightRuleType::Ifr), "---");
        assert_eq!(
            format_climb_altitude(Some(-500), FlightRuleType::Ifr),
            "---"
        );
    }
}
