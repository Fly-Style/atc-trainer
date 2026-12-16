use std::fmt::Write as _;

use atc_shared::aircraft::{AircraftState, FlightRuleType};
use gpui::{px, Pixels, SharedString};

use crate::core::UiTone;

/// Width of the read-only bottom-right Flight Plan strip.
pub const FLIGHT_PLAN_WIDTH: Pixels = px(360.0);

/// Placeholder shown when an optional or blank Flight Plan field is absent.
pub const EMPTY_FIELD: &str = "---";

/// Formatted Flight Plan field paired with whether a non-empty value was present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlightPlanField {
    pub text: SharedString,
    pub present: bool,
}

impl FlightPlanField {
    #[must_use]
    pub fn present(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            present: true,
        }
    }

    #[must_use]
    pub const fn empty() -> Self {
        Self {
            text: SharedString::new_static(EMPTY_FIELD),
            present: false,
        }
    }
}

impl AsRef<str> for FlightPlanField {
    fn as_ref(&self) -> &str {
        self.text.as_ref()
    }
}

/// Top-bar `[FPL]` toggle button view-model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlightPlanButtonProps {
    pub open: bool,
}

/// Pure read-only view-model projecting a selected aircraft's filed flight plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlightPlanProps {
    pub callsign: SharedString,
    pub type_and_wake: SharedString,
    pub adep: FlightPlanField,
    pub ades: FlightPlanField,
    pub altn: FlightPlanField,
    pub rfl: FlightPlanField,
    pub stand: FlightPlanField,
    pub route: FlightPlanField,
    pub remarks: FlightPlanField,
    pub flight_rules: FlightRuleType,
}

impl FlightPlanProps {
    #[must_use]
    pub const fn flight_rules_label(&self) -> &'static str {
        match self.flight_rules {
            FlightRuleType::Ifr => "IFR",
            FlightRuleType::Vfr => "VFR",
        }
    }

    #[must_use]
    pub const fn flight_rules_tone(&self) -> UiTone {
        match self.flight_rules {
            FlightRuleType::Ifr => UiTone::Info,
            FlightRuleType::Vfr => UiTone::Active,
        }
    }
}

/// Read-only view-model for the open Flight Plan strip overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlightPlanOverlayProps {
    pub plan: Option<FlightPlanProps>,
}

fn trimmed_field(value: Option<&str>) -> FlightPlanField {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => FlightPlanField::present(SharedString::new(text)),
        None => FlightPlanField::empty(),
    }
}

fn trimmed_or_placeholder(value: Option<&str>) -> SharedString {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => SharedString::new(text),
        None => SharedString::new_static(EMPTY_FIELD),
    }
}

#[must_use]
pub(crate) fn format_type_and_wake(aircraft: &AircraftState) -> SharedString {
    let aircraft_type = aircraft.aircraft_type.trim();
    let wake = aircraft.wake_turbulence.as_code();
    let mut text = String::with_capacity(aircraft_type.len() + 1 + wake.len());
    if aircraft_type.is_empty() {
        text.push_str(EMPTY_FIELD);
    } else {
        text.push_str(aircraft_type);
    }
    text.push('/');
    text.push_str(wake);
    SharedString::from(text)
}

fn format_rfl_field(cruise_altitude_ft: Option<i32>, flight_rules: FlightRuleType) -> FlightPlanField {
    let Some(alt) = cruise_altitude_ft.filter(|&alt| alt > 0) else {
        return FlightPlanField::empty();
    };
    let mut text = String::with_capacity(10);
    if flight_rules == FlightRuleType::Ifr && alt >= 10_000 {
        let _ = write!(text, "FL{}", alt / 100);
    } else {
        let _ = write!(text, "{alt} ft");
    }
    FlightPlanField::present(text)
}

/// Formats filed cruise altitude (`RFL`) for the Flight Plan strip:
/// - IFR `>= 10_000 ft` -> `FL360` / `FL100`
/// - Lower IFR or any VFR positive altitude -> `2500 ft` / `8000 ft`
/// - Missing or non-positive -> `---`
#[must_use]
pub fn format_rfl(cruise_altitude_ft: Option<i32>, flight_rules: FlightRuleType) -> SharedString {
    format_rfl_field(cruise_altitude_ft, flight_rules).text
}

/// Projects the read-only Flight Plan view-model for `aircraft`.
#[must_use]
pub fn flight_plan_props(aircraft: &AircraftState) -> FlightPlanProps {
    let plan = &aircraft.flight_plan;
    FlightPlanProps {
        callsign: trimmed_or_placeholder(Some(aircraft.callsign.as_str())),
        type_and_wake: format_type_and_wake(aircraft),
        adep: trimmed_field(Some(plan.departure_airfield.as_str())),
        ades: trimmed_field(Some(plan.destination_airfield.as_str())),
        altn: trimmed_field(plan.alternate_airfield.as_deref()),
        rfl: format_rfl_field(plan.cruise_altitude_ft, plan.flight_rules),
        stand: trimmed_field(aircraft.physical.stand_label.as_deref()),
        route: trimmed_field(Some(plan.route.as_str())),
        remarks: trimmed_field(Some(plan.remarks.as_str())),
        flight_rules: plan.flight_rules,
    }
}

/// Projects the Flight Plan strip overlay when `open` is `true`.
#[must_use]
pub fn flight_plan_overlay_props(
    open: bool,
    selected_aircraft: Option<&AircraftState>,
) -> Option<FlightPlanOverlayProps> {
    open.then(|| FlightPlanOverlayProps {
        plan: selected_aircraft.map(flight_plan_props),
    })
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType,
            PhysicalAircraftState, StudentAircraftState, WakeTurbulenceCategory,
        },
        ground::GroundState,
        ids::AircraftId,
    };

    use super::*;

    fn sample_aircraft(
        callsign: &str,
        aircraft_type: &str,
        wake_turbulence: WakeTurbulenceCategory,
        flight_plan: FlightPlan,
        stand_label: Option<&str>,
    ) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: callsign.into(),
            aircraft_type: aircraft_type.into(),
            wake_turbulence,
            flight_plan,
            physical: PhysicalAircraftState {
                altitude_ft: 420.0,
                stand_label: stand_label.map(str::to_owned),
                ground_state: GroundState::Cleared,
                ..PhysicalAircraftState::parked_at(50.34, 30.89, 180.0)
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    #[test]
    fn projects_complete_ifr_flight_plan_with_flight_level_rfl() {
        let aircraft = sample_aircraft(
            "AUI101",
            "B738",
            WakeTurbulenceCategory::Medium,
            FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: Some("EGKK".into()),
                cruise_altitude_ft: Some(36_000),
                route: "KAFEL L984 SUI UN858 ERSIL".into(),
                remarks: "PBN/B1D1O1S1 REG/UR-PSF".into(),
            },
            Some("100"),
        );

        let props = flight_plan_props(&aircraft);
        assert_eq!(props.callsign.as_ref(), "AUI101");
        assert_eq!(props.type_and_wake.as_ref(), "B738/M");
        assert_eq!(props.flight_rules, FlightRuleType::Ifr);
        assert_eq!(props.flight_rules_label(), "IFR");
        assert_eq!(props.adep.as_ref(), "UKBB");
        assert_eq!(props.ades.as_ref(), "EGLL");
        assert_eq!(props.altn.as_ref(), "EGKK");
        assert_eq!(props.rfl.as_ref(), "FL360");
        assert_eq!(props.stand.as_ref(), "100");
        assert_eq!(props.route.as_ref(), "KAFEL L984 SUI UN858 ERSIL");
        assert_eq!(props.remarks.as_ref(), "PBN/B1D1O1S1 REG/UR-PSF");
    }

    #[test]
    fn projects_vfr_flight_plan_in_feet_and_placeholders_for_optional_fields() {
        let vfr = sample_aircraft(
            "UR-VFR",
            "C172",
            WakeTurbulenceCategory::Light,
            FlightPlan {
                flight_rules: FlightRuleType::Vfr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "UKKK".into(),
                alternate_airfield: Some("   ".into()),
                cruise_altitude_ft: Some(2_500),
                route: String::new(),
                remarks: "   ".into(),
            },
            None,
        );

        let props = flight_plan_props(&vfr);
        assert_eq!(props.callsign.as_ref(), "UR-VFR");
        assert_eq!(props.type_and_wake.as_ref(), "C172/L");
        assert_eq!(props.flight_rules, FlightRuleType::Vfr);
        assert_eq!(props.flight_rules_label(), "VFR");
        assert_eq!(props.adep.as_ref(), "UKBB");
        assert_eq!(props.ades.as_ref(), "UKKK");
        assert_eq!(props.altn.as_ref(), EMPTY_FIELD);
        assert_eq!(props.rfl.as_ref(), "2500 ft");
        assert_eq!(props.stand.as_ref(), EMPTY_FIELD);
        assert_eq!(props.route.as_ref(), EMPTY_FIELD);
        assert_eq!(props.remarks.as_ref(), EMPTY_FIELD);

        assert_eq!(
            format_rfl(Some(10_500), FlightRuleType::Vfr).as_ref(),
            "10500 ft"
        );
        assert_eq!(
            format_rfl(Some(8_000), FlightRuleType::Ifr).as_ref(),
            "8000 ft"
        );
        assert_eq!(
            format_rfl(Some(10_000), FlightRuleType::Ifr).as_ref(),
            "FL100"
        );
        assert_eq!(format_rfl(None, FlightRuleType::Ifr).as_ref(), EMPTY_FIELD);
        assert_eq!(
            format_rfl(Some(0), FlightRuleType::Ifr).as_ref(),
            EMPTY_FIELD
        );
    }

    #[test]
    fn overlay_projects_none_when_closed_and_empty_state_when_unselected() {
        let aircraft = sample_aircraft(
            "AUI101",
            "B738",
            WakeTurbulenceCategory::Medium,
            FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: None,
                route: String::new(),
                remarks: String::new(),
            },
            None,
        );

        assert!(flight_plan_overlay_props(false, Some(&aircraft)).is_none());
        let empty = flight_plan_overlay_props(true, None).expect("open overlay");
        assert!(empty.plan.is_none());
        let populated = flight_plan_overlay_props(true, Some(&aircraft)).expect("open overlay");
        assert_eq!(populated.plan.unwrap().callsign.as_ref(), "AUI101");
    }
}
