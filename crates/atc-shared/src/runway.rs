//! Shared runway designators, course resolution, and precomputed runway catalog.
//!
//! Single owner for runway designator parsing, reciprocal computation, `TORA`/`TDZ`
//! lookup, true course calculation, and anchor centroid across `atc-shared`,
//! `atc-server`, and `atc-client`.

use std::fmt;
use std::str::FromStr;

use crate::geo::{bearing_deg, distance_m, LocalPlane};
use crate::ground::{AnchorCapability, GroundAnchor};

/// Largest distance in metres from a `TORA` anchor where a stationary aircraft can take off.
pub const TORA_TOLERANCE_M: f64 = 10.0;

const ANCHOR_PREFIX_RWY: &str = "RWY";
const ANCHOR_KIND_TORA: &str = "TORA";
const ANCHOR_KIND_TDZ: &str = "TDZ";

/// Parallel runway side designator (`L`, `C`, or `R`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RunwaySide {
    Left,
    Center,
    Right,
}

impl RunwaySide {
    /// Canonical single-character ICAO side code.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "L",
            Self::Center => "C",
            Self::Right => "R",
        }
    }

    /// Reciprocal runway side (`L` ↔ `R`, `C` → `C`).
    #[must_use]
    pub const fn reciprocal(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Center => Self::Center,
            Self::Right => Self::Left,
        }
    }
}

impl fmt::Display for RunwaySide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Parsed, normalized ICAO runway designator (e.g. `36L`, `18R`, `07`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunwayDesignator {
    pub number: u8,
    pub side: Option<RunwaySide>,
}

impl RunwayDesignator {
    /// Parse a two-digit runway designator (`01`..=`36`) with optional `L`/`C`/`R` suffix.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let bytes = trimmed.as_bytes();
        let (digits, side) = match bytes {
            [d0, d1] => ([*d0, *d1], None),
            [d0, d1, s] => {
                let side = match s.to_ascii_uppercase() {
                    b'L' => RunwaySide::Left,
                    b'C' => RunwaySide::Center,
                    b'R' => RunwaySide::Right,
                    _ => return None,
                };
                ([*d0, *d1], Some(side))
            }
            _ => return None,
        };
        if !digits[0].is_ascii_digit() || !digits[1].is_ascii_digit() {
            return None;
        }
        let number = (digits[0] - b'0') * 10 + (digits[1] - b'0');
        (1..=36)
            .contains(&number)
            .then_some(Self { number, side })
    }

    /// Parse a runway designator from an anchor ID of the form `RWY-<designator>-<kind>`.
    #[must_use]
    pub fn from_anchor_id(anchor_id: &str) -> Option<Self> {
        parse_anchor_runway_parts(anchor_id).map(|(designator, _)| designator)
    }

    /// Reciprocal runway end (`36L` ↔ `18R`, `07` ↔ `25`, `18C` ↔ `36C`).
    #[must_use]
    pub const fn reciprocal(self) -> Self {
        Self {
            number: (self.number + 17) % 36 + 1,
            side: match self.side {
                Some(side) => Some(side.reciprocal()),
                None => None,
            },
        }
    }

    /// True when two runways share the same nominal direction number (e.g. `36L` and `36R`).
    #[must_use]
    pub const fn same_axis(self, other: Self) -> bool {
        self.number == other.number
    }

    /// Fallback magnetic-nominal course (`number * 10 % 360`) when geometric endpoints are absent.
    #[must_use]
    pub fn nominal_course_deg(self) -> f64 {
        f64::from(self.number) * 10.0 % 360.0
    }
}

impl fmt::Display for RunwayDesignator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}", self.number)?;
        if let Some(side) = self.side {
            f.write_str(side.as_str())?;
        }
        Ok(())
    }
}

impl FromStr for RunwayDesignator {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or("invalid runway designator")
    }
}

fn parse_anchor_runway_parts(anchor_id: &str) -> Option<(RunwayDesignator, &str)> {
    let mut parts = anchor_id.split('-');
    let (Some(prefix), Some(designator), Some(kind), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if !prefix.eq_ignore_ascii_case(ANCHOR_PREFIX_RWY) {
        return None;
    }
    Some((RunwayDesignator::parse(designator)?, kind))
}

/// Optional WGS84 threshold pair from sector runway geometry, used as a course fallback
/// when reciprocal anchors are unavailable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunwayThresholdCoords {
    pub designator: RunwayDesignator,
    pub threshold: (f64, f64),
    pub reciprocal: (f64, f64),
}

/// Precomputed runway entry in a [`RunwayCatalog`].
#[derive(Debug, Clone, PartialEq)]
pub struct Runway {
    pub designator: RunwayDesignator,
    pub course_deg: f64,
    pub tora: Option<GroundAnchor>,
    pub tdz: Option<GroundAnchor>,
}

/// Precomputed per-airport runway index and anchor centroid.
///
/// Built once when loading an airport sector or creating a server session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunwayCatalog {
    runways: Vec<Runway>,
    centroid: Option<(f64, f64)>,
}

impl RunwayCatalog {
    /// Build a runway catalog from ground anchors alone.
    #[must_use]
    pub fn from_anchors<'a>(anchors: impl IntoIterator<Item = &'a GroundAnchor>) -> Self {
        Self::from_anchors_and_thresholds(anchors, &[])
    }

    /// Build a runway catalog from ground anchors and optional sector runway threshold pairs.
    ///
    /// True course resolution priority for each runway:
    /// 1. Own `TDZ` (or `TORA`) → reciprocal `TDZ`
    /// 2. Own `TDZ` (or `TORA`) → reciprocal `TORA`
    /// 3. Sector runway threshold pair `(threshold → reciprocal)` when available
    /// 4. Nominal fallback (`designator.number * 10 % 360`)
    #[must_use]
    pub fn from_anchors_and_thresholds<'a>(
        anchors: impl IntoIterator<Item = &'a GroundAnchor>,
        thresholds: &[RunwayThresholdCoords],
    ) -> Self {
        let mut first_plane: Option<LocalPlane> = None;
        let mut sum_east = 0.0;
        let mut sum_north = 0.0;
        let mut anchor_count: usize = 0;

        let mut entries: Vec<(RunwayDesignator, Option<GroundAnchor>, Option<GroundAnchor>)> =
            Vec::new();

        for anchor in anchors {
            let plane = *first_plane.get_or_insert_with(|| LocalPlane::at(anchor.lat_deg, anchor.lon_deg));
            let [east, north] = plane.project(anchor.lat_deg, anchor.lon_deg);
            sum_east += east;
            sum_north += north;
            anchor_count += 1;

            let Some((designator, kind)) = parse_anchor_runway_parts(anchor.id.as_str()) else {
                continue;
            };
            let is_tora = anchor.capabilities.contains(&AnchorCapability::Tora);
            let is_tdz = anchor.capabilities.contains(&AnchorCapability::Tdz);
            if !is_tora && !is_tdz {
                continue;
            }
            let slot = match entries.iter_mut().find(|(d, _, _)| *d == designator) {
                Some(existing) => existing,
                None => {
                    entries.push((designator, None, None));
                    // Pushing immediately before `last_mut` guarantees an element exists;
                    // use `if let` to avoid `unwrap` under `#![deny(clippy::unwrap_used)]`.
                    let idx = entries.len() - 1;
                    &mut entries[idx]
                }
            };
            if is_tora && (slot.1.is_none() || kind.eq_ignore_ascii_case(ANCHOR_KIND_TORA)) {
                slot.1 = Some(anchor.clone());
            }
            if is_tdz && (slot.2.is_none() || kind.eq_ignore_ascii_case(ANCHOR_KIND_TDZ)) {
                slot.2 = Some(anchor.clone());
            }
        }

        for threshold in thresholds {
            if !entries.iter().any(|(d, _, _)| *d == threshold.designator) {
                entries.push((threshold.designator, None, None));
            }
        }

        entries.sort_by_key(|(designator, _, _)| *designator);

        let runways = entries
            .iter()
            .map(|(designator, tora, tdz)| {
                let reciprocal = designator.reciprocal();
                let far = entries.iter().find(|(d, _, _)| *d == reciprocal);
                let far_tdz = far.and_then(|(_, _, far_tdz)| far_tdz.as_ref());
                let far_tora = far.and_then(|(_, far_tora, _)| far_tora.as_ref());
                let own_origin = tdz.as_ref().or(tora.as_ref());
                let far_target = far_tdz.or(far_tora);

                let course_deg = match (own_origin, far_target) {
                    (Some(own), Some(far)) => {
                        bearing_deg((own.lat_deg, own.lon_deg), (far.lat_deg, far.lon_deg))
                    }
                    _ => thresholds
                        .iter()
                        .find(|pair| pair.designator == *designator)
                        .map_or_else(
                            || designator.nominal_course_deg(),
                            |pair| bearing_deg(pair.threshold, pair.reciprocal),
                        ),
                };

                Runway {
                    designator: *designator,
                    course_deg,
                    tora: tora.clone(),
                    tdz: tdz.clone(),
                }
            })
            .collect();

        let centroid = first_plane.map(|plane| {
            let count = anchor_count as f64;
            plane.unproject([sum_east / count, sum_north / count])
        });

        Self { runways, centroid }
    }

    /// All precomputed runways sorted by [`RunwayDesignator`].
    #[must_use]
    pub fn runways(&self) -> &[Runway] {
        &self.runways
    }

    /// True if the catalog contains no runways.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.runways.is_empty()
    }

    /// Look up a runway by parsed [`RunwayDesignator`].
    #[must_use]
    pub fn get(&self, designator: RunwayDesignator) -> Option<&Runway> {
        self.runways
            .iter()
            .find(|runway| runway.designator == designator)
    }

    /// Look up a runway by raw designator string (case-insensitive).
    #[must_use]
    pub fn get_str(&self, designator: &str) -> Option<&Runway> {
        RunwayDesignator::parse(designator).and_then(|parsed| self.get(parsed))
    }

    /// Resolved true course for `designator`, falling back to `designator.nominal_course_deg()`.
    #[must_use]
    pub fn course_deg(&self, designator: RunwayDesignator) -> f64 {
        self.get(designator)
            .map_or_else(|| designator.nominal_course_deg(), |r| r.course_deg)
    }

    /// Resolved true course for a raw designator string, or `None` if unparseable.
    #[must_use]
    pub fn course_deg_str(&self, designator: &str) -> Option<f64> {
        RunwayDesignator::parse(designator).map(|parsed| self.course_deg(parsed))
    }

    /// `TDZ` anchor for `designator`, if present.
    #[must_use]
    pub fn tdz(&self, designator: RunwayDesignator) -> Option<&GroundAnchor> {
        self.get(designator)?.tdz.as_ref()
    }

    /// `TORA` anchor for `designator`, if present.
    #[must_use]
    pub fn tora(&self, designator: RunwayDesignator) -> Option<&GroundAnchor> {
        self.get(designator)?.tora.as_ref()
    }

    /// Find the runway whose `TORA` anchor lies within [`TORA_TOLERANCE_M`] of `(lat_deg, lon_deg)`.
    #[must_use]
    pub fn takeoff_runway_at(&self, lat_deg: f64, lon_deg: f64) -> Option<&Runway> {
        self.runways.iter().find(|runway| {
            runway.tora.as_ref().is_some_and(|tora| {
                distance_m((tora.lat_deg, tora.lon_deg), (lat_deg, lon_deg)) <= TORA_TOLERANCE_M
            })
        })
    }

    /// True if at least one runway in the catalog has a `TDZ` anchor.
    #[must_use]
    pub fn has_any_tdz(&self) -> bool {
        self.runways.iter().any(|runway| runway.tdz.is_some())
    }

    /// Precomputed mean WGS84 `(lat_deg, lon_deg)` of all anchors used to construct this catalog.
    #[must_use]
    pub const fn centroid(&self) -> Option<(f64, f64)> {
        self.centroid
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::AnchorSpeedClass;

    fn anchor(
        id: &str,
        lat_deg: f64,
        lon_deg: f64,
        capabilities: &[AnchorCapability],
    ) -> GroundAnchor {
        GroundAnchor {
            id: id.into(),
            lat_deg,
            lon_deg,
            speed_class: AnchorSpeedClass::Main,
            capabilities: capabilities.to_vec(),
        }
    }

    #[test]
    fn parses_designators_reciprocals_axes_and_rejects_invalid_inputs() {
        let valid_cases = [
            ("36L", 36, Some(RunwaySide::Left), "36L", "18R"),
            ("36l", 36, Some(RunwaySide::Left), "36L", "18R"),
            (" 18r ", 18, Some(RunwaySide::Right), "18R", "36L"),
            ("07", 7, None, "07", "25"),
            ("25", 25, None, "25", "07"),
            ("01C", 1, Some(RunwaySide::Center), "01C", "19C"),
            ("19c", 19, Some(RunwaySide::Center), "19C", "01C"),
        ];
        for (raw, number, side, normalized, reciprocal) in valid_cases {
            let parsed = RunwayDesignator::parse(raw).expect(raw);
            assert_eq!(parsed.number, number, "{raw}");
            assert_eq!(parsed.side, side, "{raw}");
            assert_eq!(parsed.to_string(), normalized, "{raw}");
            assert_eq!(parsed.reciprocal().to_string(), reciprocal, "{raw}");
            assert_eq!(parsed.reciprocal().reciprocal(), parsed, "{raw}");
        }

        for invalid in [
            "", "0", "7", "00", "37", "99L", "36X", "36LL", "36LR", "RWY36L", "36-L", "ab",
        ] {
            assert_eq!(RunwayDesignator::parse(invalid), None, "{invalid:?}");
        }

        let r36l = RunwayDesignator::parse("36L").unwrap();
        let r36r = RunwayDesignator::parse("36R").unwrap();
        let r18r = RunwayDesignator::parse("18R").unwrap();
        assert!(r36l.same_axis(r36r));
        assert!(!r36l.same_axis(r18r));

        assert_eq!(
            RunwayDesignator::from_anchor_id("RWY-36R-TORA"),
            Some(r36r)
        );
        assert_eq!(
            RunwayDesignator::from_anchor_id("rwy-07-tdz"),
            RunwayDesignator::parse("07")
        );
        assert_eq!(RunwayDesignator::from_anchor_id("APRON-TDZ"), None);
        assert_eq!(RunwayDesignator::from_anchor_id("RWY-37-TDZ"), None);
        assert_eq!(RunwayDesignator::from_anchor_id("RWY-36L-TDZ-EXTRA"), None);
    }

    #[test]
    fn resolves_true_course_via_far_tdz_then_far_tora_then_sector_thresholds_then_fallback() {
        use AnchorCapability::{Taxi, Tdz, Tora};

        // Case 1: Far TDZ present — uses own TDZ -> far TDZ.
        let anchors_both_tdz = [
            anchor("RWY-36L-TDZ", 50.324_584_2, 30.879_592_4, &[Tdz]),
            anchor("RWY-18R-TDZ", 50.348_259_5, 30.881_309_3, &[Tdz]),
        ];
        let cat = RunwayCatalog::from_anchors(&anchors_both_tdz);
        let c36 = cat.course_deg(RunwayDesignator::parse("36L").unwrap());
        assert!((c36 - 2.65).abs() < 0.2, "far TDZ course {c36}");

        // Case 2: Far TORA present WITHOUT far TDZ — still computes geometric true course (~2.65°),
        // rather than falling back to nominal 0.0°.
        let anchors_far_tora_only = [
            anchor("RWY-36L-TDZ", 50.324_584_2, 30.879_592_4, &[Tdz]),
            anchor("RWY-18R-TORA", 50.351_713_9, 30.881_580_6, &[Taxi, Tora]),
        ];
        let cat_far_tora = RunwayCatalog::from_anchors(&anchors_far_tora_only);
        let c36_far_tora = cat_far_tora.course_deg(RunwayDesignator::parse("36L").unwrap());
        assert!(
            (c36_far_tora - 2.68).abs() < 0.2,
            "far TORA without far TDZ course {c36_far_tora}"
        );

        // Case 3: No far anchor, but sector threshold pair is available — uses threshold bearing.
        let anchors_own_only = [anchor("RWY-36L-TDZ", 50.324_584_2, 30.879_592_4, &[Tdz])];
        let thresholds = [RunwayThresholdCoords {
            designator: RunwayDesignator::parse("36L").unwrap(),
            threshold: (50.321_247_5, 30.879_337_5),
            reciprocal: (50.351_713_9, 30.881_580_6),
        }];
        let cat_thr = RunwayCatalog::from_anchors_and_thresholds(&anchors_own_only, &thresholds);
        let c36_thr = cat_thr.course_deg(RunwayDesignator::parse("36L").unwrap());
        assert!(
            (c36_thr - 2.68).abs() < 0.2,
            "threshold fallback course {c36_thr}"
        );

        // Case 4: No reciprocal anchor and no threshold pair — falls back to nominal number * 10.
        let cat_nominal = RunwayCatalog::from_anchors(&anchors_own_only);
        assert_eq!(
            cat_nominal.course_deg(RunwayDesignator::parse("36L").unwrap()),
            0.0
        );
        assert_eq!(
            cat_nominal.course_deg(RunwayDesignator::parse("07").unwrap()),
            70.0
        );
    }

    #[test]
    fn centroid_handles_antimeridian_and_empty_catalog() {
        let anchors = [
            anchor("E", -16.8, 179.99, &[]),
            anchor("W", -16.8, -179.99, &[]),
        ];
        let (lat, lon) = RunwayCatalog::from_anchors(&anchors).centroid().unwrap();
        assert!((lat + 16.8).abs() < 1e-9);
        assert!(lon.abs() > 179.999, "centroid longitude {lon}");
        assert_eq!(RunwayCatalog::from_anchors(&[]).centroid(), None);
    }
}
