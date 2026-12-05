use std::{collections::VecDeque, fmt::Write as _};

use atc_shared::{
    aircraft::{AircraftState, PhysicalAircraftState},
    ground::bounded_corner_fillet_polyline,
    ids::AircraftId,
    protocol::TrainerCommand,
    AnchorSpeedClass, GroundAnchorId, GroundState,
};
use gpui::{Pixels, Point, SharedString};

use crate::sector::{self, Airport, Anchor};

use super::{
    anchors::{airport_anchors, supports_taxi},
    role::{InstructorInteraction, InteractionMode},
};

const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;
const ARRIVAL_TOLERANCE_M: f64 = 0.000_01;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingRouteEdit {
    pub aircraft_id: AircraftId,
    pub base_anchors: Vec<GroundAnchorId>,
    pub in_flight: VecDeque<Vec<GroundAnchorId>>,
    pub ground_state: GroundState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteLegSpeed {
    Standard15Kt,
    Main30Kt,
}

impl RouteLegSpeed {
    #[must_use]
    pub(crate) const fn from_classes(from: AnchorSpeedClass, to: AnchorSpeedClass) -> Self {
        if matches!((from, to), (AnchorSpeedClass::Main, AnchorSpeedClass::Main)) {
            Self::Main30Kt
        } else {
            Self::Standard15Kt
        }
    }

    #[must_use]
    pub(crate) const fn from_kt(speed_kt: u8) -> Self {
        if speed_kt >= 30 {
            Self::Main30Kt
        } else {
            Self::Standard15Kt
        }
    }

    #[must_use]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Standard15Kt => "15 kt",
            Self::Main30Kt => "30 kt",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RouteAnchorRow {
    pub anchor_id: SharedString,
    pub index: usize,
    pub leg_speed: Option<RouteLegSpeed>,
    pub is_current_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RouteBoxProps {
    pub rows: Vec<RouteAnchorRow>,
    pub header: SharedString,
    pub empty_hint: &'static str,
    pub can_edit: bool,
    pub picking: bool,
    pub can_undo: bool,
    pub can_clear: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoutePanelProps {
    pub route_box: RouteBoxProps,
    pub callsign: SharedString,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RouteOverlayModel {
    pub filleted_points_m: Vec<[f64; 2]>,
    pub waypoints_m: Vec<(usize, [f64; 2])>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RouteWaypointBadge {
    pub number: usize,
    pub center: Point<Pixels>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProjectedRouteOverlay {
    pub polyline: Vec<Point<Pixels>>,
    pub waypoints: Vec<RouteWaypointBadge>,
}

#[must_use]
pub(crate) const fn can_edit_ground_route(state: GroundState) -> bool {
    matches!(
        state,
        GroundState::Startup | GroundState::Arrived | GroundState::TaxiOut | GroundState::TaxiIn
    )
}

#[must_use]
pub(crate) fn aircraft_ground_route(physical: &PhysicalAircraftState) -> &[GroundAnchorId] {
    match physical.ground_state {
        GroundState::Startup | GroundState::Arrived => &physical.draft_ground_route,
        GroundState::TaxiOut | GroundState::TaxiIn => &physical.active_ground_route,
        GroundState::New
        | GroundState::Cleared
        | GroundState::Pushback
        | GroundState::DepReady
        | GroundState::Shutdown
        | GroundState::Flight => &[],
    }
}

#[must_use]
pub(crate) fn effective_ground_route<'a>(
    interaction: &'a InstructorInteraction,
    aircraft: &'a AircraftState,
) -> &'a [GroundAnchorId] {
    if !can_edit_ground_route(aircraft.physical.ground_state) {
        return &[];
    }
    if let Some(latest) = interaction
        .pending_route
        .as_ref()
        .filter(|pending| {
            pending.aircraft_id == aircraft.aircraft_id
                && pending.ground_state == aircraft.physical.ground_state
        })
        .and_then(|pending| pending.in_flight.back())
    {
        return latest;
    }
    aircraft_ground_route(&aircraft.physical)
}

fn ids_eq(left: &[GroundAnchorId], right: &[GroundAnchorId]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.as_str().eq_ignore_ascii_case(b.as_str()))
}

fn ends_with_ids(haystack: &[GroundAnchorId], needle: &[GroundAnchorId]) -> bool {
    needle.len() <= haystack.len() && ids_eq(&haystack[haystack.len() - needle.len()..], needle)
}

impl InstructorInteraction {
    #[must_use]
    pub(crate) const fn picking_route(&self) -> bool {
        matches!(self.mode, InteractionMode::PickRoute) && self.selected_aircraft.is_some()
    }

    pub(crate) fn clear_pending_route(&mut self) -> bool {
        self.pending_route.take().is_some()
    }

    pub(crate) fn reconcile_pending_route(&mut self, aircraft: &AircraftState) {
        let Some(pending) = self.pending_route.as_mut() else {
            return;
        };
        if pending.aircraft_id != aircraft.aircraft_id {
            return;
        }
        if pending.ground_state != aircraft.physical.ground_state
            || !can_edit_ground_route(aircraft.physical.ground_state)
        {
            self.pending_route = None;
            return;
        }
        let auth = aircraft_ground_route(&aircraft.physical);
        // 1. FIFO exact acknowledgement of the oldest in-flight SetGroundRoute command.
        if pending
            .in_flight
            .front()
            .is_some_and(|front| ids_eq(front, auth))
        {
            pending.in_flight.pop_front();
            pending.base_anchors.clear();
            pending.base_anchors.extend(auth.iter().cloned());
            if pending.in_flight.is_empty() {
                self.pending_route = None;
            }
            return;
        }
        // 2. If only the final command remains in flight on a moving taxiing aircraft and the
        // server applied it and already drained leading anchor(s) before our snapshot arrived,
        // accept the authoritative suffix and clear pending.
        if matches!(
            aircraft.physical.ground_state,
            GroundState::TaxiOut | GroundState::TaxiIn
        ) && pending.in_flight.len() == 1
        {
            if let Some(front) = pending.in_flight.front() {
                if !auth.is_empty()
                    && auth.len() < front.len()
                    && ends_with_ids(front, auth)
                    && !ends_with_ids(&pending.base_anchors, auth)
                {
                    self.pending_route = None;
                }
            }
        }
    }

    pub(crate) fn cancel_route_picking(&mut self) -> bool {
        if !matches!(self.mode, InteractionMode::PickRoute) {
            return false;
        }
        self.mode = InteractionMode::Idle;
        true
    }

    pub(crate) fn toggle_route_picking(&mut self, aircraft: Option<&AircraftState>) -> bool {
        if self.selected_editable_aircraft(aircraft).is_none() {
            return false;
        }
        self.menu_anchor = None;
        self.mode = if matches!(self.mode, InteractionMode::PickRoute) {
            InteractionMode::Idle
        } else {
            InteractionMode::PickRoute
        };
        true
    }

    #[must_use]
    pub(crate) fn append_route_anchor(
        &mut self,
        aircraft: Option<&AircraftState>,
        anchor: &Anchor,
    ) -> Option<TrainerCommand> {
        if !self.picking_route() || !supports_taxi(anchor) {
            return None;
        }
        let aircraft = self.selected_editable_aircraft(aircraft)?;
        let current = effective_ground_route(self, aircraft);
        if current
            .last()
            .is_some_and(|last| last.as_str().eq_ignore_ascii_case(&anchor.id))
        {
            return None;
        }
        let mut anchor_ids = Vec::with_capacity(current.len() + 1);
        anchor_ids.extend(current.iter().cloned());
        anchor_ids.push(GroundAnchorId::new(anchor.id.as_str()));
        self.record_pending_route(aircraft, &anchor_ids);
        Some(TrainerCommand::SetGroundRoute {
            aircraft_id: aircraft.aircraft_id.clone(),
            anchor_ids,
        })
    }

    #[must_use]
    pub(crate) fn undo_route_anchor(
        &mut self,
        aircraft: Option<&AircraftState>,
    ) -> Option<TrainerCommand> {
        let aircraft = self.selected_editable_aircraft(aircraft)?;
        let current = effective_ground_route(self, aircraft);
        let (_, remaining) = current.split_last()?;
        let anchor_ids = remaining.to_vec();
        self.record_pending_route(aircraft, &anchor_ids);
        Some(TrainerCommand::SetGroundRoute {
            aircraft_id: aircraft.aircraft_id.clone(),
            anchor_ids,
        })
    }

    #[must_use]
    pub(crate) fn clear_route(
        &mut self,
        aircraft: Option<&AircraftState>,
    ) -> Option<TrainerCommand> {
        let aircraft = self.selected_editable_aircraft(aircraft)?;
        if effective_ground_route(self, aircraft).is_empty() {
            return None;
        }
        self.record_pending_route(aircraft, &[]);
        Some(TrainerCommand::SetGroundRoute {
            aircraft_id: aircraft.aircraft_id.clone(),
            anchor_ids: Vec::new(),
        })
    }

    fn record_pending_route(&mut self, aircraft: &AircraftState, next: &[GroundAnchorId]) {
        if let Some(pending) = self.pending_route.as_mut().filter(|pending| {
            pending.aircraft_id == aircraft.aircraft_id
                && pending.ground_state == aircraft.physical.ground_state
        }) {
            pending.in_flight.push_back(next.to_vec());
        } else {
            let mut in_flight = VecDeque::with_capacity(2);
            in_flight.push_back(next.to_vec());
            self.pending_route = Some(PendingRouteEdit {
                aircraft_id: aircraft.aircraft_id.clone(),
                base_anchors: aircraft_ground_route(&aircraft.physical).to_vec(),
                in_flight,
                ground_state: aircraft.physical.ground_state,
            });
        }
    }

    fn selected_editable_aircraft<'a>(
        &self,
        aircraft: Option<&'a AircraftState>,
    ) -> Option<&'a AircraftState> {
        let aircraft =
            aircraft.filter(|entry| self.selected_aircraft.as_ref() == Some(&entry.aircraft_id))?;
        can_edit_ground_route(aircraft.physical.ground_state).then_some(aircraft)
    }
}

#[must_use]
pub(crate) fn route_box_props(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    anchors: &[Anchor],
) -> RouteBoxProps {
    let state = aircraft.physical.ground_state;
    let can_edit = can_edit_ground_route(state);
    let picking = can_edit && interaction.picking_route();
    let route_ids = effective_ground_route(interaction, aircraft);
    let auth_first = aircraft_ground_route(&aircraft.physical).first();
    let pending_first_changed = interaction
        .pending_route
        .as_ref()
        .filter(|pending| pending.aircraft_id == aircraft.aircraft_id)
        .and_then(|pending| pending.in_flight.back())
        .is_some_and(|latest| match (latest.first(), auth_first) {
            (Some(a), Some(b)) => !a.as_str().eq_ignore_ascii_case(b.as_str()),
            (None, None) => false,
            _ => true,
        });
    let mut previous_class = AnchorSpeedClass::Standard;
    let mut rows = Vec::with_capacity(route_ids.len());
    for (offset, id) in route_ids.iter().enumerate() {
        let anchor = find_anchor(anchors, id);
        let to_class = anchor.map_or(AnchorSpeedClass::Standard, |entry| entry.speed_class);
        let leg_speed = if offset == 0 {
            first_leg_speed(&aircraft.physical, to_class, anchors, pending_first_changed)
        } else {
            Some(RouteLegSpeed::from_classes(previous_class, to_class))
        };
        previous_class = to_class;
        let label: SharedString = anchor.map_or_else(
            || SharedString::from(id.as_str().to_owned()),
            |entry| SharedString::from(entry.id.clone()),
        );
        rows.push(RouteAnchorRow {
            anchor_id: label,
            index: offset + 1,
            leg_speed,
            is_current_target: offset == 0,
        });
    }
    let has_rows = !rows.is_empty();
    RouteBoxProps {
        header: route_header(rows.len()),
        rows,
        empty_hint: route_empty_hint(state, picking),
        can_edit,
        picking,
        can_undo: can_edit && has_rows,
        can_clear: can_edit && has_rows,
    }
}

fn first_leg_speed(
    physical: &PhysicalAircraftState,
    to_class: AnchorSpeedClass,
    anchors: &[Anchor],
    pending_first_changed: bool,
) -> Option<RouteLegSpeed> {
    if to_class == AnchorSpeedClass::Standard {
        return Some(RouteLegSpeed::Standard15Kt);
    }
    match physical.ground_state {
        GroundState::Startup | GroundState::Arrived => {
            let origin = origin_anchor_class(physical, anchors).unwrap_or(AnchorSpeedClass::Standard);
            Some(RouteLegSpeed::from_classes(origin, to_class))
        }
        GroundState::TaxiOut | GroundState::TaxiIn => {
            if !pending_first_changed {
                if let Some(speed_kt) = physical.active_ground_leg_speed_kt {
                    return Some(RouteLegSpeed::from_kt(speed_kt));
                }
            }
            origin_anchor_class(physical, anchors)
                .map(|origin| RouteLegSpeed::from_classes(origin, to_class))
        }
        _ => None,
    }
}

#[must_use]
pub(crate) fn route_panel_props(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    anchors: &[Anchor],
) -> RoutePanelProps {
    RoutePanelProps {
        callsign: SharedString::from(aircraft.callsign.clone()),
        route_box: route_box_props(interaction, aircraft, anchors),
    }
}

#[must_use]
pub(crate) fn build_route_overlay(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    airport: &Airport,
    required_airport: Option<&str>,
) -> Option<RouteOverlayModel> {
    if !required_airport.is_none_or(|icao| sector::matches_icao(airport, icao)) {
        return None;
    }
    let route_ids = effective_ground_route(interaction, aircraft);
    if route_ids.is_empty() {
        return None;
    }
    let anchors = airport_anchors(Some(airport));
    let aircraft_pos_m = airport.project_geo(aircraft.physical.lat_deg, aircraft.physical.lon_deg);
    filleted_route_geometry(aircraft_pos_m, route_ids, anchors)
}

#[must_use]
pub(crate) fn filleted_route_geometry(
    aircraft_pos_m: [f64; 2],
    route_ids: &[GroundAnchorId],
    anchors: &[Anchor],
) -> Option<RouteOverlayModel> {
    if route_ids.is_empty() {
        return None;
    }
    let mut control_points = Vec::with_capacity(route_ids.len() + 1);
    let mut waypoints_m = Vec::with_capacity(route_ids.len());
    control_points.push(aircraft_pos_m);
    for (offset, id) in route_ids.iter().enumerate() {
        if let Some(anchor) = find_anchor(anchors, id) {
            control_points.push(anchor.position);
            waypoints_m.push((offset + 1, anchor.position));
        }
    }
    if waypoints_m.is_empty() {
        return None;
    }
    let filleted_points_m = bounded_corner_fillet_polyline(&control_points);
    Some(RouteOverlayModel {
        filleted_points_m,
        waypoints_m,
    })
}

#[must_use]
pub(crate) fn project_route_overlay(
    overlay: &RouteOverlayModel,
    project: impl Fn([f64; 2]) -> Point<Pixels>,
) -> ProjectedRouteOverlay {
    let mut polyline = Vec::with_capacity(overlay.filleted_points_m.len());
    for &point_m in &overlay.filleted_points_m {
        polyline.push(project(point_m));
    }
    let mut waypoints = Vec::with_capacity(overlay.waypoints_m.len());
    for &(number, position_m) in &overlay.waypoints_m {
        waypoints.push(RouteWaypointBadge {
            center: project(position_m),
            number,
        });
    }
    ProjectedRouteOverlay {
        polyline,
        waypoints,
    }
}

fn find_anchor<'a>(anchors: &'a [Anchor], id: &GroundAnchorId) -> Option<&'a Anchor> {
    anchors
        .iter()
        .find(|anchor| anchor.id.eq_ignore_ascii_case(id.as_str()))
}

fn origin_anchor_class(
    physical: &PhysicalAircraftState,
    anchors: &[Anchor],
) -> Option<AnchorSpeedClass> {
    let east_scale = (METRES_PER_DEGREE * physical.lat_deg.to_radians().cos()).max(f64::EPSILON);
    anchors
        .iter()
        .find(|anchor| {
            let lon_delta = wrap_longitude(anchor.lon_deg - physical.lon_deg);
            let east = lon_delta * east_scale;
            let north = (anchor.lat_deg - physical.lat_deg) * METRES_PER_DEGREE;
            east.hypot(north) <= ARRIVAL_TOLERANCE_M
        })
        .map(|anchor| anchor.speed_class)
}

fn wrap_longitude(degrees: f64) -> f64 {
    if (-180.0..=180.0).contains(&degrees) {
        degrees
    } else {
        (degrees + 180.0).rem_euclid(360.0) - 180.0
    }
}

#[must_use]
pub(crate) fn waypoint_number_label(number: usize) -> SharedString {
    const SMALL: &[&str] = &[
        "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        "17", "18", "19", "20",
    ];
    number
        .checked_sub(1)
        .and_then(|idx| SMALL.get(idx))
        .map_or_else(
            || SharedString::from(number.to_string()),
            |&label| SharedString::new_static(label),
        )
}

fn route_header(count: usize) -> SharedString {
    if count == 0 {
        return SharedString::new_static("TAXI ROUTE (0 ANCHORS)");
    }
    let noun = if count == 1 { "ANCHOR" } else { "ANCHORS" };
    let mut text = String::with_capacity("TAXI ROUTE (99 ANCHORS)".len());
    let _ = write!(text, "TAXI ROUTE ({count} {noun})");
    SharedString::from(text)
}

const fn route_empty_hint(state: GroundState, picking: bool) -> &'static str {
    match state {
        GroundState::New | GroundState::Cleared | GroundState::Pushback => {
            "Right-click label for clearance/pushback"
        }
        GroundState::DepReady | GroundState::Shutdown => "Ground movement complete",
        GroundState::Flight => "Airborne — ground routes unavailable",
        GroundState::Startup | GroundState::Arrived | GroundState::TaxiOut | GroundState::TaxiIn
            if picking =>
        {
            "Click taxi anchors on the map to build route"
        }
        GroundState::Startup | GroundState::Arrived | GroundState::TaxiOut | GroundState::TaxiIn => {
            "Click + Pick to select taxi anchors"
        }
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, MovementMode,
            PhysicalAircraftState, SquawkMode, StudentAircraftState, WakeTurbulenceCategory,
        },
        ids::AircraftId,
        protocol::TrainerCommand,
        AnchorCapability, AnchorSpeedClass, GroundAnchorId, GroundState,
    };
    use gpui::{point, px, size, Bounds};

    use super::{
        build_route_overlay, can_edit_ground_route, filleted_route_geometry, project_route_overlay,
        route_box_props, RouteLegSpeed,
    };
    use crate::{
        core::{
            camera::{project_map_point, viewport, MapBounds, SectorCamera},
            role::{InstructorInteraction, InteractionMode},
        },
        sector::{self, Anchor},
    };

    fn anchor(
        id: &str,
        lat_deg: f64,
        lon_deg: f64,
        position: [f64; 2],
        speed_class: AnchorSpeedClass,
        capabilities: Vec<AnchorCapability>,
    ) -> Anchor {
        Anchor {
            id: id.into(),
            lat_deg,
            lon_deg,
            position,
            speed_class,
            capabilities,
        }
    }

    fn aircraft(
        id: &str,
        ground_state: GroundState,
        movement_mode: MovementMode,
        lat_deg: f64,
        lon_deg: f64,
    ) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new(id),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: None,
                route: String::new(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg,
                lon_deg,
                heading_deg: 90.0,
                altitude_ft: 0.0,
                ground_speed_kt: if movement_mode == MovementMode::Taxiing {
                    15.0
                } else {
                    0.0
                },
                air_speed_kt: None,
                movement_mode,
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

    fn route_ids(command: Option<TrainerCommand>) -> Vec<String> {
        let Some(TrainerCommand::SetGroundRoute { anchor_ids, .. }) = command else {
            panic!("expected SetGroundRoute command");
        };
        anchor_ids
            .into_iter()
            .map(|id| id.as_str().to_owned())
            .collect()
    }

    #[test]
    fn route_mutations_append_undo_clear_and_reject_non_taxi_or_duplicate_anchors() {
        let taxi_a = anchor(
            "HOLD-C",
            50.33,
            30.88,
            [100.0, 0.0],
            AnchorSpeedClass::Standard,
            vec![AnchorCapability::Taxi],
        );
        let taxi_b = anchor(
            "TWY-B1",
            50.33,
            30.89,
            [200.0, 0.0],
            AnchorSpeedClass::Main,
            vec![AnchorCapability::Taxi],
        );
        let pushback_only = anchor(
            "PB-ONLY",
            50.33,
            30.885,
            [50.0, 0.0],
            AnchorSpeedClass::Standard,
            vec![AnchorCapability::PushbackFacing(90)],
        );

        for (state, mode, uses_draft) in [
            (GroundState::Startup, MovementMode::Holding, true),
            (GroundState::Arrived, MovementMode::Holding, true),
            (GroundState::TaxiOut, MovementMode::Taxiing, false),
            (GroundState::TaxiOut, MovementMode::Holding, false),
            (GroundState::TaxiIn, MovementMode::Taxiing, false),
            (GroundState::TaxiIn, MovementMode::Holding, false),
        ] {
            let mut ac = aircraft("ac_1", state, mode, 50.33, 30.87);
            let mut interaction = InstructorInteraction {
                selected_aircraft: Some(ac.aircraft_id.clone()),
                ..Default::default()
            };

            // Must be in PickRoute mode to append.
            assert!(interaction.append_route_anchor(Some(&ac), &taxi_a).is_none());
            assert!(interaction.toggle_route_picking(Some(&ac)));
            assert!(interaction.picking_route());

            // Non-taxi anchor is ignored cleanly.
            assert!(interaction
                .append_route_anchor(Some(&ac), &pushback_only)
                .is_none());

            // Empty route disables undo & clear.
            assert!(interaction.undo_route_anchor(Some(&ac)).is_none());
            assert!(interaction.clear_route(Some(&ac)).is_none());

            // Append first anchor.
            let first = route_ids(interaction.append_route_anchor(Some(&ac), &taxi_a));
            assert_eq!(first, ["HOLD-C"]);
            if uses_draft {
                ac.physical.draft_ground_route.push("HOLD-C".into());
            } else {
                ac.physical.active_ground_route.push("HOLD-C".into());
            }
            interaction.reconcile_pending_route(&ac);

            // Consecutive duplicate (case-insensitive) is ignored.
            assert!(interaction.append_route_anchor(Some(&ac), &taxi_a).is_none());

            // Append second anchor, then revisit first (non-consecutive is allowed).
            let second = route_ids(interaction.append_route_anchor(Some(&ac), &taxi_b));
            assert_eq!(second, ["HOLD-C", "TWY-B1"]);
            if uses_draft {
                ac.physical.draft_ground_route.push("TWY-B1".into());
            } else {
                ac.physical.active_ground_route.push("TWY-B1".into());
            }
            interaction.reconcile_pending_route(&ac);
            let third = route_ids(interaction.append_route_anchor(Some(&ac), &taxi_a));
            assert_eq!(third, ["HOLD-C", "TWY-B1", "HOLD-C"]);

            // Undo drops last pending anchor; Clear empties route.
            assert_eq!(
                route_ids(interaction.undo_route_anchor(Some(&ac))),
                ["HOLD-C", "TWY-B1"]
            );
            assert!(route_ids(interaction.clear_route(Some(&ac))).is_empty());

            // Toggling PickRoute off returns to Idle.
            assert!(interaction.toggle_route_picking(Some(&ac)));
            assert_eq!(interaction.mode, InteractionMode::Idle);
        }
    }

    #[test]
    fn rapid_route_edits_accumulate_before_server_echo_and_reconcile_cleanly() {
        let catalog = [
            anchor(
                "HOLD-C",
                50.33,
                30.88,
                [100.0, 0.0],
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            ),
            anchor(
                "TWY-B1",
                50.33,
                30.89,
                [200.0, 0.0],
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            ),
            anchor(
                "TWY-B4",
                50.334,
                30.89,
                [200.0, 400.0],
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            ),
        ];

        // 1. Rapid loop clicks A, B, A against the same cached snapshot emit [A], [A, B], [A, B, A].
        let mut ac = aircraft("ac_1", GroundState::Startup, MovementMode::Holding, 50.33, 30.87);
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(ac.aircraft_id.clone()),
            mode: InteractionMode::PickRoute,
            ..Default::default()
        };
        assert_eq!(
            route_ids(interaction.append_route_anchor(Some(&ac), &catalog[0])),
            ["HOLD-C"]
        );
        assert_eq!(
            route_ids(interaction.append_route_anchor(Some(&ac), &catalog[1])),
            ["HOLD-C", "TWY-B1"]
        );
        assert_eq!(
            route_ids(interaction.append_route_anchor(Some(&ac), &catalog[0])),
            ["HOLD-C", "TWY-B1", "HOLD-C"]
        );
        // Route box reflects pending [A, B, A] immediately.
        let pending_box = route_box_props(&interaction, &ac, &catalog);
        assert_eq!(pending_box.rows.len(), 3);
        assert_eq!(pending_box.rows[2].anchor_id.as_ref(), "HOLD-C");

        // Stale echo for Cmd1 ([A]) must pop only Cmd1 and NOT wipe [A, B, A] even though
        // [A, B, A] ends with [A]!
        ac.physical.draft_ground_route = vec![GroundAnchorId::new("HOLD-C")];
        interaction.reconcile_pending_route(&ac);
        assert!(interaction.pending_route.is_some());
        assert_eq!(
            route_ids(interaction.append_route_anchor(Some(&ac), &catalog[2])),
            ["HOLD-C", "TWY-B1", "HOLD-C", "TWY-B4"]
        );

        // Unrelated aircraft update must NOT touch ac_1's pending queue.
        let other = aircraft("ac_2", GroundState::Startup, MovementMode::Holding, 50.34, 30.87);
        interaction.reconcile_pending_route(&other);
        assert_eq!(route_box_props(&interaction, &ac, &catalog).rows.len(), 4);

        // FIFO echoes for Cmd2, Cmd3, Cmd4 drain the queue cleanly.
        for echo in [
            vec!["HOLD-C", "TWY-B1"],
            vec!["HOLD-C", "TWY-B1", "HOLD-C"],
            vec!["HOLD-C", "TWY-B1", "HOLD-C", "TWY-B4"],
        ] {
            ac.physical.draft_ground_route = echo.into_iter().map(GroundAnchorId::new).collect();
            interaction.reconcile_pending_route(&ac);
        }
        assert!(interaction.pending_route.is_none());

        // 2. Revert-before-echo: auth = [A], click B (Cmd1: [A, B]), Undo before echo (Cmd2: [A]).
        // Cmd1's echo [A, B] must NOT resurrect B if user clicks C next!
        ac.physical.draft_ground_route = vec![GroundAnchorId::new("HOLD-C")];
        assert_eq!(
            route_ids(interaction.append_route_anchor(Some(&ac), &catalog[1])),
            ["HOLD-C", "TWY-B1"]
        );
        assert_eq!(
            route_ids(interaction.undo_route_anchor(Some(&ac))),
            ["HOLD-C"]
        );
        ac.physical.draft_ground_route = vec![
            GroundAnchorId::new("HOLD-C"),
            GroundAnchorId::new("TWY-B1"),
        ];
        interaction.reconcile_pending_route(&ac);
        assert_eq!(route_box_props(&interaction, &ac, &catalog).rows.len(), 1);
        assert_eq!(
            route_ids(interaction.append_route_anchor(Some(&ac), &catalog[2])),
            ["HOLD-C", "TWY-B4"]
        );
        // Clearing pending (e.g. on CommandRejected) restores authoritative route.
        assert!(interaction.clear_pending_route());
        assert_eq!(route_box_props(&interaction, &ac, &catalog).rows.len(), 2);

        // 3. Moving aircraft on [A, B]: user clicks Undo (Cmd1: [A]), then a 1 Hz tick drains A
        // (auth = [B]) before server processes Cmd1, then server executes Cmd1 (auth = [A]).
        // FIFO queue stays in sync and clears cleanly on Cmd1's echo without getting stuck!
        let mut moving = aircraft("ac_1", GroundState::TaxiOut, MovementMode::Taxiing, 50.33, 30.885);
        moving.physical.active_ground_route = vec![
            GroundAnchorId::new("HOLD-C"),
            GroundAnchorId::new("TWY-B1"),
        ];
        assert_eq!(
            route_ids(interaction.undo_route_anchor(Some(&moving))),
            ["HOLD-C"]
        );
        // Intermediate 1 Hz tick drains HOLD-C before Cmd1 arrives at server.
        moving.physical.active_ground_route = vec![GroundAnchorId::new("TWY-B1")];
        interaction.reconcile_pending_route(&moving);
        assert!(interaction.pending_route.is_some());
        // Server processes Cmd1 and emits [HOLD-C] -> pops FIFO queue cleanly!
        moving.physical.active_ground_route = vec![GroundAnchorId::new("HOLD-C")];
        interaction.reconcile_pending_route(&moving);
        assert!(interaction.pending_route.is_none());
        assert_eq!(route_box_props(&interaction, &moving, &catalog).rows.len(), 1);
    }

    #[test]
    fn non_editable_ground_states_block_route_picking_and_mutations() {
        let taxi = anchor(
            "TWY-B1",
            50.33,
            30.89,
            [100.0, 0.0],
            AnchorSpeedClass::Main,
            vec![AnchorCapability::Taxi],
        );
        for state in [
            GroundState::New,
            GroundState::Cleared,
            GroundState::Pushback,
            GroundState::DepReady,
            GroundState::Shutdown,
            GroundState::Flight,
        ] {
            assert!(!can_edit_ground_route(state));
            let mut ac = aircraft("ac_1", state, MovementMode::Parked, 50.33, 30.88);
            ac.physical.draft_ground_route.push("TWY-B1".into());
            ac.physical.active_ground_route.push("TWY-B1".into());

            let mut interaction = InstructorInteraction {
                selected_aircraft: Some(ac.aircraft_id.clone()),
                mode: InteractionMode::PickRoute,
                ..Default::default()
            };
            assert!(!interaction.toggle_route_picking(Some(&ac)));
            assert!(interaction.append_route_anchor(Some(&ac), &taxi).is_none());
            assert!(interaction.undo_route_anchor(Some(&ac)).is_none());
            assert!(interaction.clear_route(Some(&ac)).is_none());

            let props = route_box_props(&interaction, &ac, std::slice::from_ref(&taxi));
            assert!(!props.can_edit);
            assert!(!props.picking);
            assert!(!props.can_undo);
            assert!(!props.can_clear);
            assert!(props.rows.is_empty());
            assert_eq!(props.header.as_ref(), "TAXI ROUTE (0 ANCHORS)");
        }
    }

    #[test]
    fn leg_speeds_match_taxi_route_main_to_main_rules_and_target_highlight() {
        let catalog = [
            anchor(
                "STAND-101",
                50.330,
                30.880,
                [0.0, 0.0],
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            ),
            anchor(
                "HOLD-C",
                50.330,
                30.882,
                [140.0, 0.0],
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            ),
            anchor(
                "TWY-B1",
                50.330,
                30.885,
                [350.0, 0.0],
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            ),
            anchor(
                "TWY-B4",
                50.334,
                30.885,
                [350.0, 440.0],
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            ),
            anchor(
                "HOLD-A4",
                50.334,
                30.887,
                [490.0, 440.0],
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            ),
        ];

        // 1. Departing from STAND-101 (Standard): HOLD-C (15) -> TWY-B1 (15) -> TWY-B4 (30) -> HOLD-A4 (15).
        let mut ac = aircraft("ac_1", GroundState::TaxiOut, MovementMode::Taxiing, 50.330, 30.880);
        ac.physical.active_ground_route = vec![
            GroundAnchorId::new("HOLD-C"),
            GroundAnchorId::new("TWY-B1"),
            GroundAnchorId::new("TWY-B4"),
            GroundAnchorId::new("HOLD-A4"),
        ];
        let interaction = InstructorInteraction {
            selected_aircraft: Some(ac.aircraft_id.clone()),
            mode: InteractionMode::PickRoute,
            ..Default::default()
        };
        let props = route_box_props(&interaction, &ac, &catalog);
        assert_eq!(props.header.as_ref(), "TAXI ROUTE (4 ANCHORS)");
        assert!(props.picking && props.can_edit && props.can_undo && props.can_clear);
        let summary: Vec<_> = props
            .rows
            .iter()
            .map(|row| (row.index, row.anchor_id.as_ref(), row.leg_speed, row.is_current_target))
            .collect();
        assert_eq!(
            summary,
            [
                (1, "HOLD-C", Some(RouteLegSpeed::Standard15Kt), true),
                (2, "TWY-B1", Some(RouteLegSpeed::Standard15Kt), false),
                (3, "TWY-B4", Some(RouteLegSpeed::Main30Kt), false),
                (4, "HOLD-A4", Some(RouteLegSpeed::Standard15Kt), false),
            ]
        );

        // 2. Stationary exactly at TWY-B1 (Main) heading to TWY-B4 (Main) -> leg 0 is 30 kt!
        ac.physical.lat_deg = 50.330;
        ac.physical.lon_deg = 30.885;
        ac.physical.active_ground_route = vec![
            GroundAnchorId::new("TWY-B4"),
            GroundAnchorId::new("HOLD-A4"),
        ];
        ac.physical.active_ground_leg_speed_kt = Some(30);
        let at_main = route_box_props(&interaction, &ac, &catalog);
        assert_eq!(at_main.rows[0].leg_speed, Some(RouteLegSpeed::Main30Kt));
        assert!(at_main.rows[0].is_current_target);
        assert_eq!(at_main.rows[1].leg_speed, Some(RouteLegSpeed::Standard15Kt));
        assert!(!at_main.rows[1].is_current_target);

        // 3. After leaving TWY-B1 (Main) mid-leg toward TWY-B4 (Main), authoritative leg speed
        // keeps row 0 at 30 kt rather than dropping to 15 kt.
        ac.physical.lat_deg = 50.3315;
        ac.physical.lon_deg = 30.885;
        let mid_main = route_box_props(&interaction, &ac, &catalog);
        assert_eq!(mid_main.rows[0].leg_speed, Some(RouteLegSpeed::Main30Kt));
        assert_eq!(mid_main.rows[1].leg_speed, Some(RouteLegSpeed::Standard15Kt));

        // 4. Without authoritative leg speed on an active mid-leg toward a Main anchor, the client
        // omits the unknown leg 0 speed instead of mislabeling it as 15 kt, while leg 1 remains 30 kt.
        ac.physical.active_ground_leg_speed_kt = None;
        ac.physical.lat_deg = 50.3305;
        ac.physical.lon_deg = 30.8835;
        ac.physical.active_ground_route = vec![
            GroundAnchorId::new("TWY-B1"),
            GroundAnchorId::new("TWY-B4"),
        ];
        let unknown_active = route_box_props(&interaction, &ac, &catalog);
        assert_eq!(unknown_active.rows[0].leg_speed, None);
        assert_eq!(unknown_active.rows[1].leg_speed, Some(RouteLegSpeed::Main30Kt));

        // Draft route from a non-anchor position toward TWY-B1 (Main) -> TWY-B4 (Main) knows
        // TaxiRoute::new will start from Standard -> Main (15 kt), then Main -> Main (30 kt).
        let mut draft = aircraft("ac_1", GroundState::Startup, MovementMode::Holding, 50.3305, 30.8835);
        draft.physical.draft_ground_route = vec![
            GroundAnchorId::new("TWY-B1"),
            GroundAnchorId::new("TWY-B4"),
        ];
        let draft_box = route_box_props(&interaction, &draft, &catalog);
        assert_eq!(draft_box.rows[0].leg_speed, Some(RouteLegSpeed::Standard15Kt));
        assert_eq!(draft_box.rows[1].leg_speed, Some(RouteLegSpeed::Main30Kt));

        // 5. Single anchor uses singular header noun.
        ac.physical.active_ground_route.truncate(1);
        assert_eq!(
            route_box_props(&interaction, &ac, &catalog).header.as_ref(),
            "TAXI ROUTE (1 ANCHOR)"
        );
    }

    #[test]
    fn filleted_route_starts_at_aircraft_rounds_corners_and_projects_numbered_badges() {
        let catalog = [
            anchor(
                "A1",
                0.0,
                0.0,
                [100.0, 0.0],
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            ),
            anchor(
                "A2",
                0.0,
                0.0,
                [100.0, 100.0],
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            ),
        ];
        let ids = [GroundAnchorId::new("A1"), GroundAnchorId::new("A2")];
        let overlay = filleted_route_geometry([0.0, 0.0], &ids, &catalog)
            .expect("valid route produces filleted geometry");

        assert_eq!(overlay.filleted_points_m.first().copied(), Some([0.0, 0.0]));
        assert_eq!(overlay.filleted_points_m.last().copied(), Some([100.0, 100.0]));
        // A 90-degree corner at [100, 0] with 100 m legs trims 20 m and inserts curved arc points.
        assert!(overlay.filleted_points_m.len() > 3);
        assert!(overlay
            .filleted_points_m
            .iter()
            .all(|&pt| (pt[0] - 100.0).hypot(pt[1]) > 1.0));
        assert_eq!(overlay.waypoints_m, [(1, [100.0, 0.0]), (2, [100.0, 100.0])]);

        // Project through SectorCamera into screen pixels.
        let bounds = MapBounds::from_points([[0.0, 0.0], [100.0, 100.0]]).unwrap();
        let map = Bounds::new(point(px(10.0), px(20.0)), size(px(400.0), px(400.0)));
        let transform = SectorCamera::default().layout(bounds, viewport(map));
        let project = |pos| project_map_point(transform, map.origin, pos);
        let projected = project_route_overlay(&overlay, project);
        assert_eq!(projected.polyline.len(), overlay.filleted_points_m.len());
        assert_eq!(projected.polyline[0], project([0.0, 0.0]));
        assert_eq!(projected.waypoints.len(), 2);
        assert_eq!(projected.waypoints[0].number, 1);
        assert_eq!(projected.waypoints[0].center, project([100.0, 0.0]));
        assert_eq!(projected.waypoints[1].number, 2);
        assert_eq!(projected.waypoints[1].center, project([100.0, 100.0]));
    }

    #[test]
    fn route_overlay_hides_when_viewing_a_different_airport() {
        let dir = tempfile::tempdir().unwrap();
        let include = dir.path().join("Include");
        let anchors_dir = dir.path().join("anchors");
        std::fs::create_dir(&include).unwrap();
        std::fs::create_dir(&anchors_dir).unwrap();
        let manifest = dir.path().join("test.isc");
        std::fs::write(&manifest, "[GEO]\nF;aaaa.geo\n").unwrap();
        std::fs::write(include.join("aaaa.geo"), "0;0;0.01;0.01;RUNWAY;\n").unwrap();
        std::fs::write(
            anchors_dir.join("AAAA.toml"),
            "[[anchors]]\nid = 'TWY-1'\nlat = 0.005\nlon = 0.005\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let airport = &sector.airports[0];

        let mut ac = aircraft("ac_1", GroundState::Startup, MovementMode::Holding, 0.0, 0.0);
        ac.physical.draft_ground_route.push("TWY-1".into());
        let interaction = InstructorInteraction {
            selected_aircraft: Some(ac.aircraft_id.clone()),
            ..Default::default()
        };

        assert!(build_route_overlay(&interaction, &ac, airport, Some("AAAA")).is_some());
        assert!(build_route_overlay(&interaction, &ac, airport, Some("BBBB")).is_none());
    }
}
