use gpui::{px, Pixels, SharedString};

use crate::sector::{self, Airport, AirspaceBoundary, LabelKind, Sector};

pub(crate) const AIRSPACE_MENU_WIDTH: Pixels = px(208.0);

/// A map overlay that the `ARPT` toolbar dropdown can show or hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AirspaceLayer {
    CtrBoundaries,
    VfrPoints,
    TrafficPatterns,
}

/// Local viewing choice for the airport map overlays. CTR and VFR start visible; PAT is optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AirspaceOverlayState {
    pub ctr_visible: bool,
    pub vfr_visible: bool,
    pub patterns_visible: bool,
}

impl Default for AirspaceOverlayState {
    fn default() -> Self {
        Self {
            ctr_visible: true,
            vfr_visible: true,
            patterns_visible: false,
        }
    }
}

impl AirspaceOverlayState {
    pub fn toggle(&mut self, layer: AirspaceLayer) {
        match layer {
            AirspaceLayer::CtrBoundaries => self.ctr_visible = !self.ctr_visible,
            AirspaceLayer::VfrPoints => self.vfr_visible = !self.vfr_visible,
            AirspaceLayer::TrafficPatterns => self.patterns_visible = !self.patterns_visible,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AirspaceToggleProps {
    pub layer: AirspaceLayer,
    pub active: bool,
}

/// Toolbar button state for the grouped `ARPT` map-overlay dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AirspaceMenuButtonProps {
    pub label: SharedString,
    pub open: bool,
    pub active_count: usize,
}

/// Single layer row inside the `ARPT` dropdown popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AirspaceMenuRowProps {
    pub layer: AirspaceLayer,
    pub code: &'static str,
    pub label: &'static str,
    pub active: bool,
}

/// Read-only popover props for the grouped `ARPT` map-overlay dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AirspaceMenuPopoverProps {
    pub rows: Vec<AirspaceMenuRowProps>,
}

/// Overlays that the map canvas paints for the viewed airport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AirspacePaint {
    pub ctr_boundaries: bool,
    pub vfr_points: bool,
    pub traffic_patterns: bool,
}

/// Identifies a control zone by a `CTR` name token, such as `BORYSPIL_CTR` or `CTR_UKKG`.
#[must_use]
pub fn is_ctr_boundary(boundary: &AirspaceBoundary) -> bool {
    boundary
        .name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| token.eq_ignore_ascii_case("CTR"))
}

/// CTR boundaries of the viewed airport: a closed zone around its layout center or one of its
/// runway thresholds, or a zone that has the airport ICAO as a name token, such as `CTR_UKKG`.
pub fn own_ctr_boundaries<'a>(
    sector: &'a Sector,
    airport: &'a Airport,
) -> impl Iterator<Item = &'a AirspaceBoundary> + 'a {
    sector.airspace_boundaries.iter().filter(move |boundary| {
        is_ctr_boundary(boundary)
            && (names_airport(boundary, airport) || surrounds_aerodrome(boundary, airport))
    })
}

fn names_airport(boundary: &AirspaceBoundary, airport: &Airport) -> bool {
    boundary
        .name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| !token.is_empty() && sector::matches_icao(airport, token))
}

// A split zone, such as `UZHHOROD_CTR EAST` and `WEST`, can divide the layout at its center.
fn surrounds_aerodrome(boundary: &AirspaceBoundary, airport: &Airport) -> bool {
    if !boundary.closed {
        return false;
    }
    let [lon, lat] = airport.reference_lon_lat;
    let thresholds = airport
        .labels
        .iter()
        .filter(|label| label.kind == LabelKind::Runway)
        .map(|label| label.position);
    std::iter::once(airport.project_geo(lat, lon))
        .chain(thresholds)
        .any(|point| contains(boundary, airport, point))
}

// Ray casting in the airport frame, which stays valid across the anti-meridian.
fn contains(boundary: &AirspaceBoundary, airport: &Airport, [x, y]: [f64; 2]) -> bool {
    let project = |&[lon, lat]: &[f64; 2]| airport.project_geo(lat, lon);
    let Some(mut previous) = boundary.vertices.last().map(project) else {
        return false;
    };
    let mut inside = false;
    for current in boundary.vertices.iter().map(project) {
        if (current[1] > y) != (previous[1] > y)
            && x < (previous[0] - current[0]) * (y - current[1]) / (previous[1] - current[1])
                + current[0]
        {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

/// Toolbar toggles, without a toggle for a layer that the sector or airport does not provide.
#[must_use]
pub fn airspace_toggles(
    sector: &Sector,
    airport: &Airport,
    has_patterns: bool,
    state: AirspaceOverlayState,
) -> [Option<AirspaceToggleProps>; 3] {
    [
        own_ctr_boundaries(sector, airport)
            .next()
            .map(|_| AirspaceToggleProps {
                layer: AirspaceLayer::CtrBoundaries,
                active: state.ctr_visible,
            }),
        (!airport.vfr_points.is_empty()).then_some(AirspaceToggleProps {
            layer: AirspaceLayer::VfrPoints,
            active: state.vfr_visible,
        }),
        has_patterns.then_some(AirspaceToggleProps {
            layer: AirspaceLayer::TrafficPatterns,
            active: state.patterns_visible,
        }),
    ]
}

/// Grouped `ARPT` toolbar button and optional dropdown popover props.
/// Available to both Instructor and Student whenever at least one airport overlay exists.
#[must_use]
pub fn airspace_menu_props(
    sector: &Sector,
    airport: &Airport,
    has_patterns: bool,
    state: AirspaceOverlayState,
    open: bool,
) -> Option<(AirspaceMenuButtonProps, Option<AirspaceMenuPopoverProps>)> {
    let toggles = airspace_toggles(sector, airport, has_patterns, state);
    let rows: Vec<AirspaceMenuRowProps> = toggles
        .into_iter()
        .flatten()
        .map(|toggle| {
            let (code, label) = match toggle.layer {
                AirspaceLayer::CtrBoundaries => ("CTR", "CTR Boundaries"),
                AirspaceLayer::VfrPoints => ("VFR", "VFR Points"),
                AirspaceLayer::TrafficPatterns => ("PAT", "Traffic Pattern"),
            };
            AirspaceMenuRowProps {
                layer: toggle.layer,
                code,
                label,
                active: toggle.active,
            }
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    let active_count = rows.iter().filter(|row| row.active).count();
    let label = if open {
        SharedString::new_static("ARPT ▴")
    } else {
        SharedString::new_static("ARPT ▾")
    };
    let button = AirspaceMenuButtonProps {
        label,
        open,
        active_count,
    };
    let popover = open.then_some(AirspaceMenuPopoverProps { rows });
    Some((button, popover))
}

#[must_use]
pub fn airspace_paint(
    sector: &Sector,
    airport: &Airport,
    has_patterns: bool,
    state: AirspaceOverlayState,
) -> AirspacePaint {
    let [ctr, vfr, pat] = airspace_toggles(sector, airport, has_patterns, state);
    AirspacePaint {
        ctr_boundaries: ctr.is_some_and(|toggle| toggle.active),
        vfr_points: vfr.is_some_and(|toggle| toggle.active),
        traffic_patterns: pat.is_some_and(|toggle| toggle.active),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::sector::{self, Sector};

    // ZZBB sits inside ZZBB_CTR. CTR_ZZAA names ZZAA but lies far from it.
    const ZONES: &str = concat!(
        "T;ZZBB_CTR;50.10;29.90;\nT;ZZBB_CTR;50.10;30.10;\nT;ZZBB_CTR;49.90;30.10;\nT;ZZBB_CTR;49.90;29.90;\nT;ZZBB_CTR;50.10;29.90;\n",
        "T;CTR_ZZAA;40.00;10.00;\nT;CTR_ZZAA;40.10;10.10;\n",
        "T;FAR_CTR;45.00;20.00;\nT;FAR_CTR;45.10;20.00;\nT;FAR_CTR;45.10;20.10;\nT;FAR_CTR;45.00;20.00;\n",
        "T;ZZBB_TMA;50.50;29.50;\nT;ZZBB_TMA;50.50;30.50;\nT;ZZBB_TMA;49.50;30.50;\nT;ZZBB_TMA;50.50;29.50;\n",
    );

    fn sector_with(artcc_low: Option<&str>, vfi: Option<&str>) -> (tempfile::TempDir, Sector) {
        let directory = tempfile::tempdir().unwrap();
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        let mut manifest = String::from("[GEO]\nF;zzaa.geo\nF;zzbb.geo\n");
        if let Some(rows) = artcc_low {
            manifest.push_str("[ARTCC LOW]\n");
            manifest.push_str(rows);
        }
        fs::write(directory.path().join("TEST.isc"), manifest).unwrap();
        fs::write(
            include.join("zzaa.geo"),
            "48.00;25.00;48.01;25.00;RUNWAY;\n",
        )
        .unwrap();
        fs::write(
            include.join("zzbb.geo"),
            "50.00;30.00;50.01;30.00;RUNWAY;\n",
        )
        .unwrap();
        if let Some(rows) = vfi {
            fs::write(include.join("zzbb.vfi"), rows).unwrap();
        }
        let sector = sector::load(&directory.path().join("TEST.isc")).unwrap();
        (directory, sector)
    }

    fn own_names<'a>(sector: &'a Sector, icao: &str) -> Vec<&'a str> {
        let airport = sector.find_airport(icao).unwrap().1;
        own_ctr_boundaries(sector, airport)
            .map(|boundary| boundary.name.as_str())
            .collect()
    }

    #[test]
    fn ctr_boundaries_match_the_ctr_name_token_in_any_position_or_case() {
        let boundary = |name: &str| AirspaceBoundary {
            name: name.into(),
            vertices: Vec::new(),
            closed: true,
        };
        for name in [
            "BORYSPIL_CTR",
            "CTR_UKKG",
            "UZHHOROD_CTR EAST",
            "IVANO-FRANKIVS'K_CTR",
            "ctr",
        ] {
            assert!(is_ctr_boundary(&boundary(name)), "{name}");
        }
        for name in ["KYIV_TMA", "ATZ_UKIV", "AFIZ_UKBE", "UKCTRL_ZONE", "VICTR"] {
            assert!(!is_ctr_boundary(&boundary(name)), "{name}");
        }
    }

    #[test]
    fn own_ctr_boundaries_surround_the_aerodrome_or_name_its_icao() {
        let (_directory, sector) = sector_with(Some(ZONES), None);
        assert_eq!(own_names(&sector, "ZZBB"), ["ZZBB_CTR"]);
        assert_eq!(own_names(&sector, "ZZAA"), ["CTR_ZZAA"]);
    }

    #[test]
    fn own_ctr_boundaries_include_both_halves_of_a_zone_split_through_the_runway() {
        let directory = tempfile::tempdir().unwrap();
        let include = directory.path().join("Include");
        fs::create_dir(&include).unwrap();
        fs::write(
            directory.path().join("TEST.isc"),
            concat!(
                "[GEO]\nF;zzcc.geo\n[RUNWAY]\nZZCC;09;27;0;0;90;270;50.00;29.98;50.00;30.02;\n",
                "[ARTCC LOW]\n",
                "T;ZZCC_CTR WEST;50.10;29.90;\nT;ZZCC_CTR WEST;50.10;30.00;\nT;ZZCC_CTR WEST;49.90;30.00;\nT;ZZCC_CTR WEST;50.10;29.90;\n",
                "T;ZZCC_CTR EAST;50.10;30.00;\nT;ZZCC_CTR EAST;50.10;30.10;\nT;ZZCC_CTR EAST;49.90;30.00;\nT;ZZCC_CTR EAST;50.10;30.00;\n",
            ),
        )
        .unwrap();
        fs::write(
            include.join("zzcc.geo"),
            "50.00;29.98;50.00;30.02;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&directory.path().join("TEST.isc")).unwrap();
        assert_eq!(
            own_names(&sector, "ZZCC"),
            ["ZZCC_CTR WEST", "ZZCC_CTR EAST"]
        );
    }

    #[test]
    fn toggles_and_paint_follow_the_overlay_state_when_the_airport_has_ctr_vfr_and_pattern_data() {
        let (_directory, sector) = sector_with(Some(ZONES), Some("BRAVO;3000;50.02;30.01;\n"));
        let airport = sector.find_airport("ZZBB").unwrap().1;

        let mut state = AirspaceOverlayState::default();
        assert_eq!(
            airspace_toggles(&sector, airport, true, state),
            [
                Some(AirspaceToggleProps {
                    layer: AirspaceLayer::CtrBoundaries,
                    active: true,
                }),
                Some(AirspaceToggleProps {
                    layer: AirspaceLayer::VfrPoints,
                    active: true,
                }),
                Some(AirspaceToggleProps {
                    layer: AirspaceLayer::TrafficPatterns,
                    active: false,
                }),
            ]
        );
        assert_eq!(
            airspace_paint(&sector, airport, true, state),
            AirspacePaint {
                ctr_boundaries: true,
                vfr_points: true,
                traffic_patterns: false,
            }
        );

        let (btn, popover) = airspace_menu_props(&sector, airport, true, state, true).unwrap();
        assert_eq!(btn.label.as_ref(), "ARPT ▴");
        assert_eq!(btn.active_count, 2);
        let popover = popover.unwrap();
        assert_eq!(popover.rows.len(), 3);
        assert_eq!(popover.rows[2].code, "PAT");
        assert!(!popover.rows[2].active);

        state.toggle(AirspaceLayer::TrafficPatterns);
        state.toggle(AirspaceLayer::CtrBoundaries);
        assert_eq!(
            airspace_paint(&sector, airport, true, state),
            AirspacePaint {
                ctr_boundaries: false,
                vfr_points: true,
                traffic_patterns: true,
            }
        );
        state.toggle(AirspaceLayer::VfrPoints);
        state.toggle(AirspaceLayer::CtrBoundaries);
        assert_eq!(
            airspace_toggles(&sector, airport, true, state).map(|t| t.map(|t| t.active)),
            [Some(true), Some(false), Some(true)]
        );
    }

    #[test]
    fn toggles_are_hidden_and_nothing_is_painted_when_the_airport_has_no_ctr_vfr_or_pattern_data() {
        let (_directory, sector) = sector_with(None, None);
        let airport = sector.find_airport("ZZBB").unwrap().1;
        assert_eq!(
            airspace_toggles(&sector, airport, false, AirspaceOverlayState::default()),
            [None, None, None]
        );
        assert!(airspace_menu_props(
            &sector,
            airport,
            false,
            AirspaceOverlayState::default(),
            false
        )
        .is_none());
        assert_eq!(
            airspace_paint(&sector, airport, false, AirspaceOverlayState::default()),
            AirspacePaint::default()
        );

        // A CTR away from the aerodrome and the TMA around it are not own CTR data.
        let (_directory, sector) = sector_with(
            Some(concat!(
                "T;FAR_CTR;45.00;20.00;\nT;FAR_CTR;45.10;20.00;\nT;FAR_CTR;45.10;20.10;\nT;FAR_CTR;45.00;20.00;\n",
                "T;ZZBB_TMA;50.50;29.50;\nT;ZZBB_TMA;50.50;30.50;\nT;ZZBB_TMA;49.50;30.50;\nT;ZZBB_TMA;50.50;29.50;\n",
            )),
            None,
        );
        let airport = sector.find_airport("ZZBB").unwrap().1;
        assert_eq!(
            airspace_toggles(&sector, airport, false, AirspaceOverlayState::default()),
            [None, None, None]
        );
    }
}
