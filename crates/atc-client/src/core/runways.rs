use std::{borrow::Cow, fmt::Write as _};

use atc_shared::aircraft::AircraftState;
use gpui::{px, Pixels, SharedString};

use crate::sector::{Airport, RunwayEnd, SidProcedure};

use super::lists::candidate_sids;

pub(crate) const RUNWAY_PICKER_WIDTH: Pixels = px(280.0);

/// Runway operation direction toggled independently in the student Runway-in-Use picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunwayUse {
    Dep,
    Arr,
}

/// Student-local active runway selections seeded from `SessionState.active_runway`.
///
/// Toggling runways never mutates server state or per-aircraft `student.assigned_runway` marks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveRunways {
    dep_runways: Vec<String>,
    arr_runways: Vec<String>,
}

impl ActiveRunways {
    /// Returns an empty set of active runways.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            dep_runways: Vec::new(),
            arr_runways: Vec::new(),
        }
    }

    /// Seeds both `DEP` and `ARR` active runway sets from a session's `active_runway` string.
    ///
    /// Supports single (`"36R"`) and delimited (`"36R, 36L"`, `"36R/36L"`) runway lists.
    #[must_use]
    pub fn from_session_runway(active_runway: &str, airport_runways: &[RunwayEnd]) -> Self {
        let mut parsed = Vec::new();
        for token in active_runway.split([',', '/']) {
            let trimmed = token.trim();
            if trimmed.is_empty() {
                continue;
            }
            let canonical = canonical_runway_name(trimmed, airport_runways);
            if !parsed
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(&canonical))
            {
                parsed.push(canonical);
            }
        }
        sort_by_airport_order(&mut parsed, airport_runways);
        Self {
            arr_runways: parsed.clone(),
            dep_runways: parsed,
        }
    }

    #[must_use]
    pub fn dep_runways(&self) -> &[String] {
        &self.dep_runways
    }

    #[must_use]
    pub fn arr_runways(&self) -> &[String] {
        &self.arr_runways
    }

    #[must_use]
    pub fn is_active(&self, runway: &str, kind: RunwayUse) -> bool {
        let runway = runway.trim();
        if runway.is_empty() {
            return false;
        }
        let list = match kind {
            RunwayUse::Dep => &self.dep_runways,
            RunwayUse::Arr => &self.arr_runways,
        };
        list.iter().any(|entry| entry.eq_ignore_ascii_case(runway))
    }

    #[must_use]
    pub const fn has_any(&self) -> bool {
        !self.dep_runways.is_empty() || !self.arr_runways.is_empty()
    }

    /// Toggles `runway` in the requested `DEP` or `ARR` set without modifying the other set.
    ///
    /// Returns `false` if `runway` is empty or whitespace-only.
    pub fn toggle(&mut self, runway: &str, kind: RunwayUse, airport_runways: &[RunwayEnd]) -> bool {
        let trimmed = runway.trim();
        if trimmed.is_empty() {
            return false;
        }
        let target = match kind {
            RunwayUse::Dep => &mut self.dep_runways,
            RunwayUse::Arr => &mut self.arr_runways,
        };
        if let Some(index) = target
            .iter()
            .position(|entry| entry.eq_ignore_ascii_case(trimmed))
        {
            target.remove(index);
        } else {
            target.push(canonical_runway_name(trimmed, airport_runways));
            sort_by_airport_order(target, airport_runways);
        }
        true
    }

    /// Formats the compact top-bar button label summarizing active `DEP` and `ARR` runways.
    #[must_use]
    pub fn summary_label(&self) -> Cow<'static, str> {
        match (self.dep_runways.as_slice(), self.arr_runways.as_slice()) {
            ([], []) => Cow::Borrowed("RWY: None ▾"),
            ([dep], [arr]) if dep.eq_ignore_ascii_case(arr) => Cow::Owned(format!("RWY: {dep} ▾")),
            (dep, []) => Cow::Owned(format!("RWY: D {} ▾", dep.join(","))),
            ([], arr) => Cow::Owned(format!("RWY: A {} ▾", arr.join(","))),
            (dep, arr) => Cow::Owned(format!("RWY: D {} · A {} ▾", dep.join(","), arr.join(","))),
        }
    }

    /// Counts published SIDs across all currently active `DEP` runways.
    #[must_use]
    pub fn active_sid_count(&self, airport_sids: &[SidProcedure]) -> usize {
        if self.dep_runways.is_empty() {
            return 0;
        }
        airport_sids
            .iter()
            .filter(|sid| {
                self.dep_runways
                    .iter()
                    .any(|runway| sid.runway.eq_ignore_ascii_case(runway))
            })
            .count()
    }

    /// Returns candidate SIDs for `aircraft` filtered by its `assigned_runway`, falling back
    /// to the student's active `DEP` runways when no runway is assigned yet.
    ///
    /// When `aircraft` has no `assigned_runway` and no `DEP` runways are active, returns an empty
    /// list (matching [`Self::active_sid_count`] == `0`).
    #[must_use]
    pub fn sid_candidates_for_aircraft<'a>(
        &self,
        aircraft: &AircraftState,
        airport_sids: &'a [SidProcedure],
    ) -> Vec<&'a SidProcedure> {
        if let Some(assigned) = aircraft
            .student
            .assigned_runway
            .as_deref()
            .map(str::trim)
            .filter(|runway| !runway.is_empty())
        {
            candidate_sids(&[assigned], &aircraft.flight_plan.route, airport_sids)
        } else if self.dep_runways.is_empty() {
            Vec::new()
        } else {
            candidate_sids(&self.dep_runways, &aircraft.flight_plan.route, airport_sids)
        }
    }
}

pub(crate) struct RunwayButtonProps {
    pub label: SharedString,
    pub open: bool,
    pub has_active: bool,
}

pub(crate) struct RunwayPickerRowProps {
    pub index: usize,
    pub name: SharedString,
    pub course: SharedString,
    pub dep_active: bool,
    pub arr_active: bool,
}

pub(crate) struct RunwayPickerProps {
    pub header: SharedString,
    pub rows: Vec<RunwayPickerRowProps>,
    pub footer: SharedString,
}

pub(crate) fn runway_button_props(active: &ActiveRunways, open: bool) -> RunwayButtonProps {
    let label = match active.summary_label() {
        Cow::Borrowed(text) => SharedString::new_static(text),
        Cow::Owned(text) => SharedString::from(text),
    };
    RunwayButtonProps {
        label,
        open,
        has_active: active.has_any(),
    }
}

pub(crate) fn runway_picker_props(airport: &Airport, active: &ActiveRunways) -> RunwayPickerProps {
    let mut rows = Vec::with_capacity(airport.runways.len());
    for runway in &airport.runways {
        rows.push(RunwayPickerRowProps {
            index: rows.len(),
            name: runway.name.clone().into(),
            course: format_course(runway.course_deg),
            dep_active: active.is_active(&runway.name, RunwayUse::Dep),
            arr_active: active.is_active(&runway.name, RunwayUse::Arr),
        });
    }
    for extra in active
        .dep_runways()
        .iter()
        .chain(active.arr_runways().iter())
    {
        if !rows
            .iter()
            .any(|row| row.name.as_ref().eq_ignore_ascii_case(extra))
        {
            rows.push(RunwayPickerRowProps {
                index: rows.len(),
                name: extra.clone().into(),
                course: SharedString::new_static("---"),
                dep_active: active.is_active(extra, RunwayUse::Dep),
                arr_active: active.is_active(extra, RunwayUse::Arr),
            });
        }
    }

    RunwayPickerProps {
        header: format!("{} · RUNWAYS IN USE", airport.id.to_ascii_uppercase()).into(),
        rows,
        footer: format_sid_footer(airport, active).into(),
    }
}

fn format_course(course_deg: Option<u16>) -> SharedString {
    match course_deg {
        Some(deg) => {
            let mut label = String::with_capacity(5);
            let _ = write!(label, "{deg:03}°");
            label.into()
        }
        None => SharedString::new_static("---"),
    }
}

fn format_sid_footer(airport: &Airport, active: &ActiveRunways) -> String {
    let dep_summary = if active.dep_runways().is_empty() {
        Cow::Borrowed("None")
    } else {
        Cow::Owned(active.dep_runways().join(", "))
    };
    let count = active.active_sid_count(&airport.sids);
    let noun = if count == 1 { "SID" } else { "SIDs" };
    if airport.sids.is_empty() {
        format!("SID source: DEP {dep_summary} · 0 SIDs (no .sid data)")
    } else {
        let base_icao = airport
            .id
            .split(['-', '_'])
            .next()
            .unwrap_or(&airport.id)
            .to_ascii_lowercase();
        format!("SID source: DEP {dep_summary} · {count} {noun} ({base_icao}.sid)")
    }
}

fn canonical_runway_name(runway: &str, airport_runways: &[RunwayEnd]) -> String {
    airport_runways
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(runway))
        .map_or_else(|| runway.to_ascii_uppercase(), |entry| entry.name.clone())
}

fn sort_by_airport_order(runways: &mut [String], airport_runways: &[RunwayEnd]) {
    runways.sort_by_key(|name| {
        airport_runways
            .iter()
            .position(|entry| entry.name.eq_ignore_ascii_case(name))
            .unwrap_or(usize::MAX)
    });
}

#[cfg(test)]
mod tests {
    use std::fs;

    use atc_shared::{
        aircraft::{
            AircraftOrigin, FlightPlan, FlightRuleType, MovementMode, PhysicalAircraftState,
            SquawkMode, StudentAircraftState, WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
    };

    use crate::sector;

    use super::*;

    fn ukbb_runways() -> Vec<RunwayEnd> {
        vec![
            RunwayEnd {
                name: "18L".into(),
                course_deg: Some(183),
            },
            RunwayEnd {
                name: "36R".into(),
                course_deg: Some(3),
            },
            RunwayEnd {
                name: "18R".into(),
                course_deg: Some(183),
            },
            RunwayEnd {
                name: "36L".into(),
                course_deg: Some(3),
            },
        ]
    }

    fn ukbb_sids() -> Vec<SidProcedure> {
        vec![
            SidProcedure {
                runway: "36R".into(),
                name: "KAFE1R".into(),
                exit_fix: "KAFEL".into(),
            },
            SidProcedure {
                runway: "36R".into(),
                name: "BASO1R".into(),
                exit_fix: "BASOR".into(),
            },
            SidProcedure {
                runway: "36L".into(),
                name: "BASO1L".into(),
                exit_fix: "BASOR".into(),
            },
            SidProcedure {
                runway: "36L".into(),
                name: "GOTA2L".into(),
                exit_fix: "GOTAP".into(),
            },
            SidProcedure {
                runway: "18L".into(),
                name: "BASO1D".into(),
                exit_fix: "BASOR".into(),
            },
        ]
    }

    fn sample_airport(runways: Vec<RunwayEnd>, sids: Vec<SidProcedure>) -> Airport {
        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("TEST.isc");
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        fs::write(
            include.join("ukbb.geo"),
            "50.00;30.00;50.01;30.00;RUNWAY;\n",
        )
        .unwrap();
        let mut airport = sector::load(&manifest).unwrap().airports.remove(0);
        airport.runways = runways;
        airport.sids = sids;
        airport
    }

    fn sample_aircraft(assigned_runway: Option<&str>, route: &str) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: route.into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg: 50.345,
                lon_deg: 30.8947,
                heading_deg: 180.0,
                altitude_ft: 427.0,
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                vertical_speed_fpm: 0.0,
                movement_mode: MovementMode::Parked,
                squawk_mode: SquawkMode::Standby,
                squawk_code: None,
                stand_label: Some("100".into()),
                ground_state: GroundState::New,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
            },
            student: StudentAircraftState {
                assigned_runway: assigned_runway.map(str::to_owned),
                ..StudentAircraftState::default()
            },
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    #[test]
    fn projects_runway_picker_rows_courses_and_footer() {
        let mut airport = sample_airport(ukbb_runways(), ukbb_sids());
        airport.runways.push(RunwayEnd {
            name: "09".into(),
            course_deg: None,
        });
        let mut active = ActiveRunways::from_session_runway("36R", &airport.runways);
        active.toggle("36L", RunwayUse::Dep, &airport.runways);
        active.toggle("27", RunwayUse::Arr, &airport.runways);

        let props = runway_picker_props(&airport, &active);
        assert_eq!(props.header.as_ref(), "UKBB · RUNWAYS IN USE");
        assert_eq!(
            props.footer.as_ref(),
            "SID source: DEP 36R, 36L · 4 SIDs (ukbb.sid)"
        );
        assert_eq!(props.rows.len(), 6);
        assert_eq!(props.rows[0].name.as_ref(), "18L");
        assert_eq!(props.rows[0].course.as_ref(), "183°");
        assert!(!props.rows[0].dep_active && !props.rows[0].arr_active);
        assert_eq!(props.rows[1].name.as_ref(), "36R");
        assert_eq!(props.rows[1].course.as_ref(), "003°");
        assert!(props.rows[1].dep_active && props.rows[1].arr_active);
        assert_eq!(props.rows[3].name.as_ref(), "36L");
        assert!(props.rows[3].dep_active && !props.rows[3].arr_active);
        assert_eq!(props.rows[4].name.as_ref(), "09");
        assert_eq!(props.rows[4].course.as_ref(), "---");
        assert_eq!(props.rows[5].name.as_ref(), "27");
        assert_eq!(props.rows[5].course.as_ref(), "---");
        assert!(!props.rows[5].dep_active && props.rows[5].arr_active);

        let singular_airport = sample_airport(
            ukbb_runways(),
            vec![SidProcedure {
                runway: "18L".into(),
                name: "BASO1D".into(),
                exit_fix: "BASOR".into(),
            }],
        );
        let single_dep = ActiveRunways::from_session_runway("18L", &singular_airport.runways);
        assert_eq!(
            runway_picker_props(&singular_airport, &single_dep)
                .footer
                .as_ref(),
            "SID source: DEP 18L · 1 SID (ukbb.sid)"
        );

        let no_sids_airport = sample_airport(ukbb_runways(), Vec::new());
        assert_eq!(
            runway_picker_props(&no_sids_airport, &single_dep)
                .footer
                .as_ref(),
            "SID source: DEP 18L · 0 SIDs (no .sid data)"
        );
    }

    #[test]
    fn seeds_dep_and_arr_from_session_active_runway() {
        let runways = ukbb_runways();

        let single = ActiveRunways::from_session_runway(" 36r ", &runways);
        assert_eq!(single.dep_runways(), &["36R"]);
        assert_eq!(single.arr_runways(), &["36R"]);
        assert_eq!(single.summary_label(), "RWY: 36R ▾");

        let multi = ActiveRunways::from_session_runway("36L, 36R", &runways);
        assert_eq!(multi.dep_runways(), &["36R", "36L"]);
        assert_eq!(multi.arr_runways(), &["36R", "36L"]);
        assert_eq!(multi.summary_label(), "RWY: D 36R,36L · A 36R,36L ▾");

        let empty = ActiveRunways::from_session_runway("   ", &runways);
        assert!(empty.dep_runways().is_empty());
        assert!(empty.arr_runways().is_empty());
        assert!(!empty.has_any());
        assert_eq!(empty.summary_label(), "RWY: None ▾");
    }

    #[test]
    fn toggles_dep_and_arr_independently_for_single_split_and_multi_runway_ops() {
        let runways = ukbb_runways();
        let mut active = ActiveRunways::from_session_runway("36R", &runways);
        assert_eq!(active.summary_label(), "RWY: 36R ▾");

        // Split DEP 36R / ARR 36L
        assert!(active.toggle("36L", RunwayUse::Arr, &runways));
        assert!(active.toggle("36R", RunwayUse::Arr, &runways));
        assert_eq!(active.dep_runways(), &["36R"]);
        assert_eq!(active.arr_runways(), &["36L"]);
        assert_eq!(active.summary_label(), "RWY: D 36R · A 36L ▾");

        // Multi-runway DEP 36R,36L and ARR 36R,36L
        assert!(active.toggle("36L", RunwayUse::Dep, &runways));
        assert!(active.toggle("36R", RunwayUse::Arr, &runways));
        assert_eq!(active.dep_runways(), &["36R", "36L"]);
        assert_eq!(active.arr_runways(), &["36R", "36L"]);
        assert_eq!(active.summary_label(), "RWY: D 36R,36L · A 36R,36L ▾");

        // DEP-only
        assert!(active.toggle("36R", RunwayUse::Arr, &runways));
        assert!(active.toggle("36L", RunwayUse::Arr, &runways));
        assert_eq!(active.summary_label(), "RWY: D 36R,36L ▾");

        // Deselect all
        assert!(active.toggle("36R", RunwayUse::Dep, &runways));
        assert!(active.toggle("36L", RunwayUse::Dep, &runways));
        assert_eq!(active.summary_label(), "RWY: None ▾");

        // ARR-only
        assert!(active.toggle("36L", RunwayUse::Arr, &runways));
        assert_eq!(active.summary_label(), "RWY: A 36L ▾");

        // Blank runway is ignored
        assert!(!active.toggle("   ", RunwayUse::Dep, &runways));
    }

    #[test]
    fn counts_active_sids_across_selected_dep_runways_only() {
        let runways = ukbb_runways();
        let sids = ukbb_sids();
        let mut active = ActiveRunways::from_session_runway("36R", &runways);
        assert_eq!(active.active_sid_count(&sids), 2);

        // Toggling ARR runways does not affect DEP SID count.
        active.toggle("36L", RunwayUse::Arr, &runways);
        assert_eq!(active.active_sid_count(&sids), 2);

        // Adding 36L for DEP sums 36R + 36L SIDs.
        active.toggle("36L", RunwayUse::Dep, &runways);
        assert_eq!(active.active_sid_count(&sids), 4);

        // Clearing DEP runways yields 0 active SIDs.
        active.toggle("36R", RunwayUse::Dep, &runways);
        active.toggle("36L", RunwayUse::Dep, &runways);
        assert_eq!(active.active_sid_count(&sids), 0);
    }

    #[test]
    fn sid_candidates_fall_back_to_active_dep_runways_without_mutating_aircraft() {
        let runways = ukbb_runways();
        let sids = ukbb_sids();
        let unassigned = sample_aircraft(None, "BASOR M857 GERVI");
        let assigned = sample_aircraft(Some("18L"), "BASOR M857 GERVI");

        let mut active = ActiveRunways::from_session_runway("36R", &runways);
        let initial_unassigned: Vec<&str> = active
            .sid_candidates_for_aircraft(&unassigned, &sids)
            .into_iter()
            .map(|sid| sid.name.as_str())
            .collect();
        assert_eq!(initial_unassigned, vec!["BASO1R", "KAFE1R"]);

        // Enabling 36L for DEP immediately expands fallback SIDs for unassigned aircraft.
        active.toggle("36L", RunwayUse::Dep, &runways);
        let multi_unassigned: Vec<&str> = active
            .sid_candidates_for_aircraft(&unassigned, &sids)
            .into_iter()
            .map(|sid| sid.name.as_str())
            .collect();
        assert_eq!(
            multi_unassigned,
            vec!["BASO1R", "BASO1L", "KAFE1R", "GOTA2L"]
        );

        // Aircraft with an explicit assigned_runway keeps its own runway filter and mark.
        let assigned_sids: Vec<&str> = active
            .sid_candidates_for_aircraft(&assigned, &sids)
            .into_iter()
            .map(|sid| sid.name.as_str())
            .collect();
        assert_eq!(assigned_sids, vec!["BASO1D"]);
        assert_eq!(assigned.student.assigned_runway.as_deref(), Some("18L"));
        assert_eq!(unassigned.student.assigned_runway, None);

        // Clearing every DEP runway returns zero fallback SIDs (matching active_sid_count == 0)
        // while keeping lists::candidate_sids unrestricted for empty slices.
        active.toggle("36R", RunwayUse::Dep, &runways);
        active.toggle("36L", RunwayUse::Dep, &runways);
        assert_eq!(active.active_sid_count(&sids), 0);
        assert!(active
            .sid_candidates_for_aircraft(&unassigned, &sids)
            .is_empty());
        assert_eq!(
            active
                .sid_candidates_for_aircraft(&assigned, &sids)
                .into_iter()
                .map(|sid| sid.name.as_str())
                .collect::<Vec<_>>(),
            vec!["BASO1D"]
        );
        assert_eq!(
            candidate_sids::<&str>(&[], "BASOR M857 GERVI", &sids).len(),
            sids.len()
        );
    }
}
