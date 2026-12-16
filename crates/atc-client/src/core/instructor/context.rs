use atc_shared::{
    aircraft::AircraftState,
    ids::AtcCallsign,
    pattern::{TrafficPatternDefinition, VfrReportingPoint},
    runway::RunwayCatalog,
    session::{AtcPosition, DEFAULT_TRANSITION_ALTITUDE_FT},
};

use crate::sector::Anchor;

/// Borrowed context for the selected aircraft within the active airport and session state.
///
/// Built once by `WorkspaceState` (or a test fixture) and threaded through instructor command
/// builders, feature offers, and menu/panel projections.
#[derive(Debug, Clone, Copy)]
pub struct OpsContext<'a> {
    pub aircraft: &'a AircraftState,
    pub anchors: &'a [Anchor],
    pub published_patterns: &'a [TrafficPatternDefinition],
    pub vfr_points: &'a [VfrReportingPoint],
    pub active_runway: Option<&'a str>,
    pub in_session: bool,
    pub emulated_neighbors: &'a [AtcCallsign],
    pub atc_positions: &'a [AtcPosition],
    pub transition_altitude_ft: i32,
}

impl<'a> OpsContext<'a> {
    /// Builds a minimal local context for `aircraft` with the given `anchors`.
    #[must_use]
    pub const fn new(aircraft: &'a AircraftState, anchors: &'a [Anchor]) -> Self {
        Self {
            aircraft,
            anchors,
            published_patterns: &[],
            vfr_points: &[],
            active_runway: None,
            in_session: false,
            emulated_neighbors: &[],
            atc_positions: &[],
            transition_altitude_ft: DEFAULT_TRANSITION_ALTITUDE_FT,
        }
    }

    #[must_use]
    pub fn runway_catalog(&self) -> RunwayCatalog {
        RunwayCatalog::from_anchors(self.anchors.iter().map(|anchor| &anchor.ground))
    }
}
