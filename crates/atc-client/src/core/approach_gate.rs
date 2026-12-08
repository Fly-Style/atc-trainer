//! Approach gate geometry for the runways that the tower controller selects for arrivals.

use crate::sector::Airport;

/// The default gate length for every runway, until approach procedures give real fixes.
pub const APPROACH_GATE_LENGTH_NM: u8 = 10;

const METRES_PER_NM: f64 = 1_852.0;

/// The extended centerline of one arrival runway, in map metres.
#[derive(Debug, Clone, PartialEq)]
pub struct ApproachGate {
    pub runway: String,
    pub threshold: [f64; 2],
    /// One point for each whole nautical mile from the threshold. The last point is the gate end.
    pub range_marks: Vec<[f64; 2]>,
}

/// Returns one gate for each arrival runway that has threshold coordinates in the sector files.
#[must_use]
pub fn approach_gates(airport: &Airport, arrival_runways: &[String]) -> Vec<ApproachGate> {
    arrival_runways
        .iter()
        .filter_map(|runway| {
            let threshold = airport
                .runway_thresholds
                .iter()
                .find(|threshold| threshold.runway.eq_ignore_ascii_case(runway))?;
            let [x, y] = threshold.position;
            let [far_x, far_y] = threshold.reciprocal_position;
            let length = (x - far_x).hypot(y - far_y);
            let outbound = [(x - far_x) / length, (y - far_y) / length];
            let range_marks = (1..=APPROACH_GATE_LENGTH_NM)
                .map(|nm| {
                    let distance = f64::from(nm) * METRES_PER_NM;
                    [
                        outbound[0].mul_add(distance, x),
                        outbound[1].mul_add(distance, y),
                    ]
                })
                .collect();
            Some(ApproachGate {
                runway: threshold.runway.clone(),
                threshold: threshold.position,
                range_marks,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::sector;

    fn ukbb_airport() -> Airport {
        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("TEST.isc");
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        fs::write(&manifest, "[GEO]\nF;ukbb.geo\n[RUNWAY]\nF;ukbb.rwy\n").unwrap();
        fs::write(
            include.join("ukbb.geo"),
            "50.33;30.90;50.36;30.90;RUNWAY;\n",
        )
        .unwrap();
        fs::write(
            include.join("ukbb.rwy"),
            "UKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
        )
        .unwrap();
        sector::load(&manifest).unwrap().airports.remove(0)
    }

    #[test]
    fn approach_gate_extends_ten_nm_from_the_arrival_threshold_away_from_the_runway() {
        let airport = ukbb_airport();
        let threshold_36r = airport.project_geo(50.324_619, 30.903_833);

        let gates = approach_gates(&airport, &["36R".into()]);

        assert_eq!(gates.len(), 1);
        let gate = &gates[0];
        assert_eq!(gate.runway, "36R");
        assert!((gate.threshold[0] - threshold_36r[0]).abs() < 1.0);
        assert!((gate.threshold[1] - threshold_36r[1]).abs() < 1.0);
        assert_eq!(gate.range_marks.len(), 10);
        let end = gate.range_marks[9];
        let length = (end[0] - gate.threshold[0]).hypot(end[1] - gate.threshold[1]);
        assert!((length - 18_520.0).abs() < 1.0, "{length}");
        // Runway 36R lands to the north, so its gate points south of the threshold.
        assert!(end[1] < gate.threshold[1] - 18_000.0);
    }

    #[test]
    fn only_selected_arrival_runways_with_thresholds_get_a_gate() {
        let airport = ukbb_airport();

        assert!(approach_gates(&airport, &[]).is_empty());
        assert!(approach_gates(&airport, &["18R".into()]).is_empty());
        let gates = approach_gates(&airport, &["18l".into(), "36R".into()]);
        let runways: Vec<_> = gates.iter().map(|gate| gate.runway.as_str()).collect();
        assert_eq!(runways, ["18L", "36R"]);
        // Runway 18L lands to the south, so its gate points north of the threshold.
        assert!(gates[0].range_marks[9][1] > gates[0].threshold[1] + 18_000.0);
    }
}
