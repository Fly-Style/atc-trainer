use gpui::{px, Pixels, SharedString};

use crate::sector::Airport;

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

/// Toolbar toggles, without a toggle for a layer that the airport does not provide.
#[must_use]
pub fn airspace_toggles(
    airport: &Airport,
    has_patterns: bool,
    state: AirspaceOverlayState,
) -> [Option<AirspaceToggleProps>; 3] {
    [
        (!airport.ctr_zones.is_empty()).then_some(AirspaceToggleProps {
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
    airport: &Airport,
    has_patterns: bool,
    state: AirspaceOverlayState,
    open: bool,
) -> Option<(AirspaceMenuButtonProps, Option<AirspaceMenuPopoverProps>)> {
    let toggles = airspace_toggles(airport, has_patterns, state);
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
    airport: &Airport,
    has_patterns: bool,
    state: AirspaceOverlayState,
) -> AirspacePaint {
    let [ctr, vfr, pat] = airspace_toggles(airport, has_patterns, state);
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

    #[test]
    fn toggles_and_paint_follow_the_overlay_state_when_the_airport_has_ctr_vfr_and_pattern_data() {
        let (_directory, sector) = sector_with(Some(ZONES), Some("BRAVO;3000;50.02;30.01;\n"));
        let airport = sector.find_airport("ZZBB").unwrap().1;

        let mut state = AirspaceOverlayState::default();
        assert_eq!(
            airspace_toggles(airport, true, state),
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
            airspace_paint(airport, true, state),
            AirspacePaint {
                ctr_boundaries: true,
                vfr_points: true,
                traffic_patterns: false,
            }
        );

        let (btn, popover) = airspace_menu_props(airport, true, state, true).unwrap();
        assert_eq!(btn.label.as_ref(), "ARPT ▴");
        assert_eq!(btn.active_count, 2);
        let popover = popover.unwrap();
        assert_eq!(popover.rows.len(), 3);
        assert_eq!(popover.rows[2].code, "PAT");
        assert!(!popover.rows[2].active);

        state.toggle(AirspaceLayer::TrafficPatterns);
        state.toggle(AirspaceLayer::CtrBoundaries);
        assert_eq!(
            airspace_paint(airport, true, state),
            AirspacePaint {
                ctr_boundaries: false,
                vfr_points: true,
                traffic_patterns: true,
            }
        );
        state.toggle(AirspaceLayer::VfrPoints);
        state.toggle(AirspaceLayer::CtrBoundaries);
        assert_eq!(
            airspace_toggles(airport, true, state).map(|t| t.map(|t| t.active)),
            [Some(true), Some(false), Some(true)]
        );
    }

    #[test]
    fn toggles_are_hidden_and_nothing_is_painted_when_the_airport_has_no_ctr_vfr_or_pattern_data() {
        let (_directory, sector) = sector_with(None, None);
        let airport = sector.find_airport("ZZBB").unwrap().1;
        assert_eq!(
            airspace_toggles(airport, false, AirspaceOverlayState::default()),
            [None, None, None]
        );
        assert!(airspace_menu_props(airport, false, AirspaceOverlayState::default(), false).is_none());
        assert_eq!(
            airspace_paint(airport, false, AirspaceOverlayState::default()),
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
            airspace_toggles(airport, false, AirspaceOverlayState::default()),
            [None, None, None]
        );
    }
}
