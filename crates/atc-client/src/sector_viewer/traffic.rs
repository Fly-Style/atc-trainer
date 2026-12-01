use atc_shared::aircraft::{AircraftState, LabelControlState};

use super::silhouettes::{self, AircraftDimensions};
use crate::aurora::{self, Airport};

pub struct TrafficRenderItem<'a> {
    pub position_m: [f64; 2],
    pub accent_rgb: u32,
    aircraft: &'a AircraftState,
}

impl TrafficRenderItem<'_> {
    #[must_use]
    pub fn heading_deg(&self) -> f64 {
        f64::from(self.aircraft.physical.heading_deg)
    }

    #[must_use]
    pub fn dimensions(&self) -> AircraftDimensions {
        silhouettes::aircraft_dimensions(
            &self.aircraft.aircraft_type,
            self.aircraft.wake_turbulence,
        )
    }

    #[must_use]
    pub fn label_lines(&self) -> (String, String) {
        let aircraft = self.aircraft;
        let wake_code = aircraft.wake_turbulence.as_code();
        let mut line1 = String::with_capacity(
            aircraft.callsign.len() + aircraft.aircraft_type.len() + wake_code.len() + 2,
        );
        line1.push_str(&aircraft.callsign);
        line1.push(' ');
        line1.push_str(&aircraft.aircraft_type);
        line1.push('/');
        line1.push_str(wake_code);

        let destination = aircraft.flight_plan.destination_airfield.trim();
        let runway = aircraft
            .student
            .assigned_runway
            .as_deref()
            .unwrap_or_default()
            .trim();
        let status = aircraft.student.status.short_label().unwrap_or_default();
        let mut line2 = String::with_capacity(
            destination.len() + runway.len() + status.len() + ' '.len_utf8() + " · ".len(),
        );
        line2.push_str(destination);
        if !runway.is_empty() {
            if !line2.is_empty() {
                line2.push(' ');
            }
            line2.push_str(runway);
        }
        if !status.is_empty() {
            if !line2.is_empty() {
                line2.push_str(" · ");
            }
            line2.push_str(status);
        }
        (line1, line2)
    }
}

const fn control_color(state: LabelControlState) -> u32 {
    match state {
        LabelControlState::Free => 0x00e0_e4e1,
        LabelControlState::Assumed => 0x0071_daa1,
        LabelControlState::Transferred => 0x0067_cde8,
    }
}

pub fn build_render_items<'a>(
    required_airport: Option<&str>,
    viewed_airport: &'a Airport,
    aircraft: &'a [AircraftState],
) -> impl Iterator<Item = TrafficRenderItem<'a>> + 'a {
    let aircraft = if required_airport.is_none_or(|icao| aurora::matches_icao(viewed_airport, icao))
    {
        aircraft
    } else {
        &[]
    };
    aircraft.iter().map(move |aircraft| TrafficRenderItem {
        position_m: viewed_airport
            .project_geo(aircraft.physical.lat_deg, aircraft.physical.lon_deg),
        accent_rgb: control_color(aircraft.student.label_control),
        aircraft,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use atc_shared::{
        aircraft::{AircraftState, LabelControlState, StudentStatus},
        scenario::ScenarioFile,
    };

    use super::{build_render_items, control_color};
    use crate::aurora::{self, Sector};

    fn sector_with_stand() -> Sector {
        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("UKBU.isc");
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        fs::write(
            include.join("ukbb.geo"),
            "50.33;30.88;50.34;30.89;RUNWAY;\n",
        )
        .unwrap();
        fs::write(include.join("ukbb.gts"), "100;UKBB;50.335;30.887;\n").unwrap();
        aurora::load(&manifest).unwrap()
    }

    fn stand_scenario(sector: &Sector) -> Vec<AircraftState> {
        let mut scenario = ScenarioFile::from_toml_str(include_str!(
            "../../../../docs/scenarios/ukbb-ground-sample.toml"
        ))
        .unwrap();
        scenario.aircraft.truncate(1);
        let (_, resolved) = sector.resolve_scenario(&scenario).unwrap();
        resolved.aircraft
    }

    #[test]
    fn formats_compact_labels_for_every_student_status() {
        let sector = sector_with_stand();
        let mut aircraft = stand_scenario(&sector);
        let airport = &sector.airports[0];

        for (status, runway, expected) in [
            (StudentStatus::Cleared, Some("36R"), "EGLL 36R · CLR"),
            (StudentStatus::None, None, "EGLL"),
            (StudentStatus::None, Some("36R"), "EGLL 36R"),
            (StudentStatus::Pushback, Some("36R"), "EGLL 36R · PUSH"),
            (StudentStatus::Startup, None, "EGLL · STUP"),
            (StudentStatus::TaxiOut, None, "EGLL · TXO"),
            (StudentStatus::TaxiIn, None, "EGLL · TXI"),
            (StudentStatus::Lineup, Some("36R"), "EGLL 36R · LNUP"),
            (StudentStatus::Takeoff, Some("36R"), "EGLL 36R · TKOF"),
        ] {
            aircraft[0].student.status = status;
            aircraft[0].student.assigned_runway = runway.map(str::to_owned);
            let item = build_render_items(Some("UKBB"), airport, &aircraft)
                .next()
                .unwrap();
            let (first, second) = item.label_lines();
            assert_eq!(
                (first.as_str(), second.as_str()),
                ("AUI101 B738/M", expected)
            );
        }
    }

    #[test]
    fn maps_label_control_states_to_distinct_colors() {
        let free = control_color(LabelControlState::Free);
        let assumed = control_color(LabelControlState::Assumed);
        let transferred = control_color(LabelControlState::Transferred);
        assert_ne!(free, assumed);
        assert_ne!(free, transferred);
        assert_ne!(assumed, transferred);
    }

    #[test]
    fn filters_traffic_to_the_required_airport_including_layout_variants() {
        let mut sector = sector_with_stand();
        let aircraft = stand_scenario(&sector);
        let airport = &mut sector.airports[0];

        for (viewed, required, expected) in [
            ("UKBB", Some("UKBB"), 1),
            ("UKBB_LAYOUT", Some("ukbb"), 1),
            ("UKLL", Some("UKBB"), 0),
            ("UKLL", None, 1),
        ] {
            airport.id = viewed.into();
            assert_eq!(
                build_render_items(required, airport, &aircraft).count(),
                expected
            );
        }
    }

    #[test]
    fn projects_stand_resolved_aircraft_to_the_exact_stand_position() {
        let sector = sector_with_stand();
        let aircraft = stand_scenario(&sector);
        let airport = &sector.airports[0];
        let item = build_render_items(Some("UKBB"), airport, &aircraft)
            .next()
            .unwrap();

        assert_eq!(item.position_m, airport.stands[0].position);
    }
}
