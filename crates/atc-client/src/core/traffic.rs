use std::{collections::HashMap, ops::Range, sync::Arc};

use atc_shared::{
    aircraft::{AircraftModel, AircraftState, FlightRuleType, MovementMode},
    ground::GroundState,
    ids::AircraftId,
    scenario::ResolvedScenario,
};
use gpui::{point, px, size, Bounds, Pixels, Point, Size};

use super::{
    lists::{classify_list_bucket, ListBucket},
    session::CachedSession,
    silhouettes::SILHOUETTE_VERTEX_COUNT,
    transfers::{control_accent_rgb, control_visual_state, transfer_badge_parts},
    visibility::AircraftVisibilityPolicy,
};
use crate::sector::{self, Airport};

/// Padding and interaction constants for aircraft labels (both roles).
pub const LABEL_LINE_GAP_PX: f32 = 1.0;
pub const LABEL_ACCENT_WIDTH_PX: f32 = 2.0;
pub const LABEL_BORDER_WIDTH_PX: f32 = 0.5;
pub const LABEL_DEFAULT_GAP_PX: f32 = 18.0;
pub const LABEL_MAX_OFFSET_PX: f32 = 240.0;
pub const LABEL_DRAG_THRESHOLD_PX: f32 = 4.0;
/// Vertical speed (ft/min) above which an airborne label shows a climb or descent sign.
pub const LABEL_TREND_THRESHOLD_FPM: f32 = 100.0;

/// Font size and line height of one aircraft label row.
/// Label warning for an aircraft on `BASE-TO-FINAL` without a landing clearance.
pub(crate) const NO_LANDING_CLEARANCE_SUFFIX: &str = " · NO LDG CLR";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelFont {
    Primary,
    Secondary,
    CompactPrimary,
    CompactSecondary,
}

impl LabelFont {
    #[must_use]
    pub const fn size_px(self) -> f32 {
        match self {
            Self::Primary => 13.0,
            Self::Secondary => 12.0,
            Self::CompactPrimary => 11.0,
            Self::CompactSecondary => 9.0,
        }
    }

    #[must_use]
    pub const fn line_height_px(self) -> f32 {
        match self {
            Self::Primary => 16.0,
            Self::Secondary => 15.0,
            Self::CompactPrimary => 13.0,
            Self::CompactSecondary => 11.0,
        }
    }
}

/// Where the aircraft is; selects the label border colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelSurface {
    Ground,
    Airborne,
}

/// One text row of an aircraft label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelRow {
    pub text: String,
    pub font: LabelFont,
    /// Byte range of the wake turbulence category letter, painted in its own colour.
    pub wake: Option<Range<usize>>,
}

impl LabelRow {
    fn plain(text: String, font: LabelFont) -> Self {
        Self {
            text,
            font,
            wake: None,
        }
    }

    /// `callsign`, then `before_wake`, the wake letter, and `after_wake`.
    fn identity(
        callsign: &str,
        before_wake: &str,
        wake: &str,
        after_wake: &str,
        font: LabelFont,
    ) -> Self {
        let start = callsign.len() + before_wake.len();
        Self {
            text: format!("{callsign}{before_wake}{wake}{after_wake}"),
            font,
            wake: Some(start..start + wake.len()),
        }
    }
}

/// Text rows and box style of one aircraft label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AircraftLabel {
    pub surface: LabelSurface,
    /// Smaller padding for the default airborne label.
    pub compact: bool,
    pub rows: Vec<LabelRow>,
}

impl AircraftLabel {
    /// Left and top distance from the box origin to the first text row.
    #[must_use]
    pub fn text_inset(&self) -> Point<Pixels> {
        if self.compact {
            point(px(7.0), px(3.0))
        } else {
            point(px(10.0), px(5.0))
        }
    }

    fn right_inset_px(&self) -> f32 {
        if self.compact {
            4.0
        } else {
            5.0
        }
    }

    /// Outer box size around rows whose widest shaped line is `text_width`.
    #[must_use]
    pub fn box_size(&self, text_width: Pixels) -> Size<Pixels> {
        let inset = self.text_inset();
        let text_height: f32 = self
            .rows
            .iter()
            .map(|row| row.font.line_height_px())
            .sum::<f32>()
            + LABEL_LINE_GAP_PX * self.rows.len().saturating_sub(1) as f32;
        size(
            text_width + inset.x + px(self.right_inset_px()),
            px(text_height) + inset.y * 2.0,
        )
    }
}

pub struct TrafficRenderItem<'a> {
    pub position_m: [f64; 2],
    aircraft: &'a AircraftState,
    pub accent_rgb: u32,
    is_arrival: bool,
    /// Instructor-only warning; never set on a student scope.
    warn_no_landing_clearance: bool,
}

impl TrafficRenderItem<'_> {
    #[must_use]
    pub fn aircraft_id(&self) -> &AircraftId {
        &self.aircraft.aircraft_id
    }

    #[must_use]
    pub fn heading_deg(&self) -> f64 {
        f64::from(self.aircraft.physical.heading_deg)
    }

    #[must_use]
    pub fn aircraft_model(&self) -> AircraftModel {
        self.aircraft.model()
    }

    /// World-space endpoint (`[east_m, north_m]`) of a 1-minute predicted movement vector for
    /// airborne aircraft, or `None` for ground / stationary aircraft.
    #[must_use]
    pub fn one_minute_vector_end_m(&self) -> Option<[f64; 2]> {
        let physical = &self.aircraft.physical;
        if physical.ground_state != GroundState::Flight
            || physical.movement_mode != MovementMode::Airborne
        {
            return None;
        }
        let speed_kt = f64::from(physical.ground_speed_kt);
        if !speed_kt.is_finite() || speed_kt <= 0.0 || !physical.heading_deg.is_finite() {
            return None;
        }
        // 1 minute at `speed_kt` knots = `speed_kt * (1852 m / 60 min)`.
        let distance_m = speed_kt * (1_852.0 / 60.0);
        let (sin_h, cos_h) = f64::from(physical.heading_deg).to_radians().sin_cos();
        Some([
            self.position_m[0] + distance_m * sin_h,
            self.position_m[1] + distance_m * cos_h,
        ])
    }

    /// Projects the label text: `expanded` is true while the cursor is on the aircraft or label.
    #[must_use]
    pub fn label(&self, expanded: bool, transition_altitude_ft: i32) -> AircraftLabel {
        let aircraft = self.aircraft;
        let callsign = aircraft.callsign.as_str();
        let wake = aircraft.wake_turbulence.as_code();
        let rules = match aircraft.flight_plan.flight_rules {
            FlightRuleType::Ifr => " I",
            FlightRuleType::Vfr => " V",
        };
        if aircraft.physical.ground_state != GroundState::Flight {
            let rows = if expanded {
                let before_wake = format!(" {}/", aircraft.aircraft_type);
                let detail = self.ground_detail_line();
                let mut rows = vec![LabelRow::identity(
                    callsign,
                    &before_wake,
                    wake,
                    "",
                    LabelFont::Primary,
                )];
                if !detail.is_empty() {
                    rows.push(LabelRow::plain(detail, LabelFont::Secondary));
                }
                rows
            } else {
                vec![LabelRow::identity(
                    callsign,
                    " ",
                    wake,
                    rules,
                    LabelFont::Primary,
                )]
            };
            return AircraftLabel {
                surface: LabelSurface::Ground,
                compact: false,
                rows,
            };
        }

        let physical = &aircraft.physical;
        let route = aircraft
            .student
            .assigned_sid
            .as_deref()
            .map(str::trim)
            .filter(|sid| !sid.is_empty())
            .unwrap_or("—");
        let altitude = format_label_altitude(
            physical.altitude_ft,
            physical.vertical_speed_fpm,
            transition_altitude_ft,
        );
        let warning = if self.warn_no_landing_clearance {
            NO_LANDING_CLEARANCE_SUFFIX
        } else {
            ""
        };
        let rows = if expanded {
            let speed = if physical.ground_speed_kt.is_finite() {
                physical.ground_speed_kt.max(0.0).round() as u32
            } else {
                0
            };
            let scratchpad = aircraft
                .student
                .scratchpad
                .as_deref()
                .map(str::trim)
                .filter(|scratchpad| !scratchpad.is_empty());
            let badge = transfer_badge_parts(&aircraft.student);
            let mut third = altitude;
            if let Some(scratchpad) = scratchpad {
                third.push_str(" · ");
                third.push_str(scratchpad);
            }
            if let Some((arrow, tag)) = badge {
                third.push_str(" · ");
                third.push(arrow);
                third.push_str(&tag);
            }
            third.push_str(warning);
            vec![
                LabelRow::identity(callsign, " ", wake, "", LabelFont::Primary),
                LabelRow::plain(format!("{route} {speed:03}"), LabelFont::Secondary),
                LabelRow::plain(third, LabelFont::Secondary),
            ]
        } else {
            vec![
                LabelRow::identity(callsign, " ", wake, rules, LabelFont::CompactPrimary),
                LabelRow::plain(
                    format!("{route} {altitude}{warning}"),
                    LabelFont::CompactSecondary,
                ),
            ]
        };
        AircraftLabel {
            surface: LabelSurface::Airborne,
            compact: !expanded,
            rows,
        }
    }

    /// Ground detail row: airfield, runway, status, scratchpad, and transfer cue.
    fn ground_detail_line(&self) -> String {
        let aircraft = self.aircraft;
        let airport = if self.is_arrival {
            let adep = aircraft.flight_plan.departure_airfield.trim();
            if adep.is_empty() {
                aircraft.flight_plan.destination_airfield.trim()
            } else {
                adep
            }
        } else {
            aircraft.flight_plan.destination_airfield.trim()
        };
        let runway = aircraft
            .student
            .assigned_runway
            .as_deref()
            .unwrap_or_default()
            .trim();
        let status = aircraft.student.status.short_label().unwrap_or_default();
        let scratchpad = aircraft
            .student
            .scratchpad
            .as_deref()
            .unwrap_or_default()
            .trim();
        let badge = transfer_badge_parts(&aircraft.student);
        let badge_len = badge
            .as_ref()
            .map_or(0, |(arrow, tag)| arrow.len_utf8() + tag.len());
        let mut line2 = String::with_capacity(
            airport.len()
                + runway.len()
                + status.len()
                + scratchpad.len()
                + badge_len
                + ' '.len_utf8()
                + " · ".len() * 3,
        );
        line2.push_str(airport);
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
        if !scratchpad.is_empty() {
            if !line2.is_empty() {
                line2.push_str(" · ");
            }
            line2.push_str(scratchpad);
        }
        if let Some((arrow, tag)) = badge {
            if !line2.is_empty() {
                line2.push_str(" · ");
            }
            line2.push(arrow);
            line2.push_str(&tag);
        }
        line2
    }
}

/// Formats an airborne altitude in hundreds of feet with a climb (`+`) or descent (`-`) sign.
///
/// At and above `transition_altitude_ft` the value is a flight level, such as `F090`.
#[must_use]
pub fn format_label_altitude(
    altitude_ft: f32,
    vertical_speed_fpm: f32,
    transition_altitude_ft: i32,
) -> String {
    let altitude_ft = if altitude_ft.is_finite() {
        altitude_ft.max(0.0)
    } else {
        0.0
    };
    let hundreds = (altitude_ft / 100.0).round() as u32;
    let prefix = if altitude_ft >= transition_altitude_ft as f32 {
        "F"
    } else {
        ""
    };
    let trend = if vertical_speed_fpm > LABEL_TREND_THRESHOLD_FPM {
        "+"
    } else if vertical_speed_fpm < -LABEL_TREND_THRESHOLD_FPM {
        "-"
    } else {
        ""
    };
    format!("{prefix}{hundreds:03}{trend}")
}

pub fn build_render_items<'a>(
    required_airport: Option<&str>,
    viewed_airport: &'a Airport,
    aircraft: &'a [AircraftState],
    visibility: AircraftVisibilityPolicy,
) -> impl Iterator<Item = TrafficRenderItem<'a>> + 'a {
    let aircraft = if required_airport.is_none_or(|icao| sector::matches_icao(viewed_airport, icao))
    {
        aircraft
    } else {
        &[]
    };
    aircraft
        .iter()
        .filter(move |aircraft| visibility.is_visible(aircraft))
        .map(move |aircraft| TrafficRenderItem {
            position_m: viewed_airport
                .project_geo(aircraft.physical.lat_deg, aircraft.physical.lon_deg),
            accent_rgb: control_accent_rgb(control_visual_state(&aircraft.student)),
            is_arrival: matches!(
                classify_list_bucket(aircraft, viewed_airport),
                ListBucket::Arrival
            ),
            warn_no_landing_clearance: visibility == AircraftVisibilityPolicy::All
                && aircraft.physical.awaits_landing_clearance(),
            aircraft,
        })
}

/// Local per-client screen-space offsets for aircraft labels, keyed by [`AircraftId`].
///
/// Offsets are stored as `[dx, dy]` in pixels from the aircraft's projected center to the
/// label box's top-left origin, and are never synchronized over WebSocket.
#[derive(Debug, Default)]
pub struct LabelOffsetStore {
    offsets: HashMap<AircraftId, [f32; 2]>,
}

impl LabelOffsetStore {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }

    #[must_use]
    pub fn get(&self, aircraft_id: &AircraftId) -> Option<[f32; 2]> {
        self.offsets.get(aircraft_id).copied()
    }

    pub fn set(&mut self, aircraft_id: &AircraftId, offset: [f32; 2]) -> [f32; 2] {
        let clamped = clamp_label_offset(offset);
        if let Some(existing) = self.offsets.get_mut(aircraft_id) {
            *existing = clamped;
        } else {
            self.offsets.insert(aircraft_id.clone(), clamped);
        }
        clamped
    }

    pub fn clear(&mut self) {
        self.offsets.clear();
    }
}

/// Clamps a screen-space label offset to finite pixels within `[-LABEL_MAX_OFFSET_PX, LABEL_MAX_OFFSET_PX]`.
#[must_use]
pub fn clamp_label_offset(offset: [f32; 2]) -> [f32; 2] {
    offset.map(|axis| {
        if axis.is_finite() {
            axis.clamp(-LABEL_MAX_OFFSET_PX, LABEL_MAX_OFFSET_PX)
        } else {
            0.0
        }
    })
}

/// Screen-space geometry of a rendered aircraft label for hit-testing and dragging.
#[derive(Debug, Clone)]
pub struct RenderedAircraftLabel {
    pub aircraft_id: AircraftId,
    pub aircraft_center: Point<Pixels>,
    pub bounds: Bounds<Pixels>,
}

pub(crate) struct RenderedAircraftMarker {
    pub aircraft_id: AircraftId,
    pub bounds: Bounds<Pixels>,
    pub vertices: [Point<Pixels>; SILHOUETTE_VERTEX_COUNT],
    pub vertex_count: usize,
}

impl RenderedAircraftMarker {
    fn contains(&self, position: Point<Pixels>) -> bool {
        if !self.bounds.contains(&position) {
            return false;
        }
        let vertices = &self.vertices[..self.vertex_count];
        let mut inside = false;
        for (&start, &end) in vertices.iter().zip(vertices.iter().cycle().skip(1)) {
            let offset = position - start;
            let edge = end - start;
            let (x, y) = (f32::from(offset.x), f32::from(offset.y));
            let (dx, dy) = (f32::from(edge.x), f32::from(edge.y));
            let length_squared = dx * dx + dy * dy;
            if length_squared > 0.0 {
                let along = ((x * dx + y * dy) / length_squared).clamp(0.0, 1.0);
                // Include the half-pixel outline used when painting the marker.
                if (x - along * dx).powi(2) + (y - along * dy).powi(2) <= 0.25 {
                    return true;
                }
            }
            if (start.y > position.y) != (end.y > position.y) && x < y * dx / dy {
                inside = !inside;
            }
        }
        inside
    }
}

pub(crate) enum AircraftHit<'a> {
    Label(&'a RenderedAircraftLabel),
    Silhouette(&'a AircraftId),
}

#[derive(Default)]
pub(crate) struct TrafficLayout {
    pub label_offsets: LabelOffsetStore,
    pub labels: Vec<RenderedAircraftLabel>,
    pub markers: Vec<RenderedAircraftMarker>,
    /// Aircraft whose label is expanded because the cursor is on its label or silhouette.
    pub hovered: Option<AircraftId>,
}

impl TrafficLayout {
    pub fn hit_test(&self, position: Point<Pixels>) -> Option<AircraftHit<'_>> {
        if let Some(label) = hit_test_label(&self.labels, position) {
            return Some(AircraftHit::Label(label));
        }
        self.markers
            .iter()
            .rev()
            .find(|marker| marker.contains(position))
            .map(|marker| AircraftHit::Silhouette(&marker.aircraft_id))
    }

    /// Sets the hovered aircraft from the cursor `position` (`None` when the cursor left the map).
    ///
    /// Returns `true` when the hovered aircraft changed and the map must repaint.
    pub fn update_hover(&mut self, position: Option<Point<Pixels>>) -> bool {
        let hovered = position
            .and_then(|position| self.hit_test(position))
            .map(|hit| match hit {
                AircraftHit::Label(label) => label.aircraft_id.clone(),
                AircraftHit::Silhouette(id) => id.clone(),
            });
        if hovered == self.hovered {
            return false;
        }
        self.hovered = hovered;
        true
    }
}

/// Returns the topmost painted label containing `position`, respecting paint order.
#[must_use]
pub fn hit_test_label(
    labels: &[RenderedAircraftLabel],
    position: Point<Pixels>,
) -> Option<&RenderedAircraftLabel> {
    labels
        .iter()
        .rev()
        .find(|label| label.bounds.contains(&position))
}

/// Resizes a placed label to `dimensions` while keeping its origin, moved only to stay inside `map`.
#[must_use]
pub fn grow_label_in_place(
    label: Bounds<Pixels>,
    dimensions: Size<Pixels>,
    map: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let max_x = (map.bottom_right().x - dimensions.width).max(map.origin.x);
    let max_y = (map.bottom_right().y - dimensions.height).max(map.origin.y);
    let origin = point(
        label.origin.x.min(max_x).max(map.origin.x),
        label.origin.y.min(max_y).max(map.origin.y),
    );
    Bounds::new(origin, dimensions)
}

/// Places a label from a custom per-aircraft screen-space offset, clamping the box inside `map`.
#[must_use]
pub fn placed_label_from_offset(
    aircraft_center: Point<Pixels>,
    offset: [f32; 2],
    dimensions: Size<Pixels>,
    map: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    if dimensions.width > map.size.width || dimensions.height > map.size.height {
        return None;
    }
    let [dx, dy] = clamp_label_offset(offset);
    let max_x = map.bottom_right().x - dimensions.width;
    let max_y = map.bottom_right().y - dimensions.height;
    let origin = point(
        (aircraft_center.x + px(dx)).clamp(map.origin.x, max_x),
        (aircraft_center.y + px(dy)).clamp(map.origin.y, max_y),
    );
    Some(Bounds::new(origin, dimensions))
}

/// Computes a sensible default placement around `anchor_bounds` without overlapping `occupied`,
/// falling back to the first in-bounds candidate when the apron is crowded so labels remain usable.
#[must_use]
pub fn default_label_placement(
    anchor_bounds: Bounds<Pixels>,
    dimensions: Size<Pixels>,
    gap: Pixels,
    map: Bounds<Pixels>,
    occupied: &[Bounds<Pixels>],
) -> Option<Bounds<Pixels>> {
    if dimensions.height > map.size.height || dimensions.width > map.size.width {
        return None;
    }
    let center = anchor_bounds.center();
    let half_w = dimensions.width / 2.0;
    let half_h = dimensions.height / 2.0;
    let cx = center
        .x
        .clamp(map.origin.x + half_w, map.bottom_right().x - half_w)
        - half_w;
    let cy = center
        .y
        .clamp(map.origin.y + half_h, map.bottom_right().y - half_h)
        - half_h;
    let right_x = anchor_bounds.right() + gap;
    let left_x = anchor_bounds.left() - gap - dimensions.width;
    let above_y = anchor_bounds.top() - gap - dimensions.height;
    let below_y = anchor_bounds.bottom() + gap;

    let candidates = [
        point(right_x, cy),
        point(left_x, cy),
        point(cx, above_y),
        point(cx, below_y),
        point(right_x, above_y),
        point(left_x, above_y),
        point(right_x, below_y),
        point(left_x, below_y),
    ];

    let mut fallback = None;
    for origin in candidates {
        let candidate = Bounds::new(origin, dimensions);
        let in_map = map.contains(&candidate.origin) && map.contains(&candidate.bottom_right());
        if !in_map {
            continue;
        }
        if fallback.is_none() {
            fallback = Some(candidate);
        }
        if !occupied.iter().any(|other| candidate.intersects(other)) {
            return Some(candidate);
        }
    }

    fallback.or_else(|| {
        let max_x = map.bottom_right().x - dimensions.width;
        let max_y = map.bottom_right().y - dimensions.height;
        Some(Bounds::new(
            point(
                right_x.clamp(map.origin.x, max_x),
                above_y.clamp(map.origin.y, max_y),
            ),
            dimensions,
        ))
    })
}

/// Computes the endpoints `(aircraft_center, label_edge_point)` of a leader line connecting an
/// aircraft silhouette center to the facing edge of `label_bounds`.
///
/// Returns `None` when `aircraft_center` lies on or inside `label_bounds`.
#[must_use]
pub fn leader_line_endpoints(
    aircraft_center: Point<Pixels>,
    label_bounds: Bounds<Pixels>,
) -> Option<(Point<Pixels>, Point<Pixels>)> {
    let half_w = f32::from(label_bounds.size.width) * 0.5;
    let half_h = f32::from(label_bounds.size.height) * 0.5;
    if half_w <= 0.0 || half_h <= 0.0 {
        return None;
    }
    let center = label_bounds.center();
    let dx = f32::from(aircraft_center.x - center.x);
    let dy = f32::from(aircraft_center.y - center.y);
    if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
        return None;
    }
    let tx = if dx.abs() > f32::EPSILON {
        half_w / dx.abs()
    } else {
        f32::INFINITY
    };
    let ty = if dy.abs() > f32::EPSILON {
        half_h / dy.abs()
    } else {
        f32::INFINITY
    };
    let t = tx.min(ty);
    if !t.is_finite() || t >= 1.0 {
        return None;
    }
    let edge_point = center + point(px(dx * t), px(dy * t));
    Some((aircraft_center, edge_point))
}

/// Outcome of a left-button press/release interaction on an aircraft label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelInteractionOutcome {
    Clicked(AircraftId),
    Dragged(AircraftId),
}

pub(crate) fn crossed_drag_threshold(start: Point<Pixels>, position: Point<Pixels>) -> bool {
    let delta = position - start;
    f32::from(delta.x).hypot(delta.y.into()) >= LABEL_DRAG_THRESHOLD_PX
}

/// Tracks an in-progress left-button interaction on an aircraft label, distinguishing a short
/// click from a drag using [`LABEL_DRAG_THRESHOLD_PX`].
#[derive(Debug, Clone, PartialEq)]
pub struct LabelDrag {
    pub aircraft_id: AircraftId,
    press_position: Point<Pixels>,
    initial_offset: [f32; 2],
    dragging: bool,
}

impl LabelDrag {
    #[must_use]
    pub fn begin(
        aircraft_id: AircraftId,
        press_position: Point<Pixels>,
        initial_offset: [f32; 2],
    ) -> Self {
        Self {
            aircraft_id,
            press_position,
            initial_offset: clamp_label_offset(initial_offset),
            dragging: false,
        }
    }

    #[must_use]
    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Advances the pointer interaction. Once movement reaches [`LABEL_DRAG_THRESHOLD_PX`],
    /// transitions into dragging and persists the clamped offset for this aircraft in `offsets`.
    pub fn update(
        &mut self,
        current_position: Point<Pixels>,
        offsets: &mut LabelOffsetStore,
    ) -> Option<[f32; 2]> {
        if !self.dragging && !crossed_drag_threshold(self.press_position, current_position) {
            return None;
        }
        self.dragging = true;
        let dx = f32::from(current_position.x - self.press_position.x);
        let dy = f32::from(current_position.y - self.press_position.y);
        let next = [self.initial_offset[0] + dx, self.initial_offset[1] + dy];
        Some(offsets.set(&self.aircraft_id, next))
    }

    #[must_use]
    pub fn finish(self) -> LabelInteractionOutcome {
        if self.dragging {
            LabelInteractionOutcome::Dragged(self.aircraft_id)
        } else {
            LabelInteractionOutcome::Clicked(self.aircraft_id)
        }
    }
}

pub(crate) enum TrafficSource {
    Session(Arc<CachedSession>),
    Scenario(Arc<ResolvedScenario>),
}

impl TrafficSource {
    #[must_use]
    pub(crate) fn required_airport(&self) -> Option<&str> {
        match self {
            Self::Session(session) => session.state.airport_icao.as_deref(),
            Self::Scenario(scenario) => Some(scenario.airport_icao.as_str()),
        }
    }

    #[must_use]
    pub(crate) fn transition_altitude_ft(&self) -> i32 {
        match self {
            Self::Session(session) => session.state.transition_altitude_ft,
            Self::Scenario(scenario) => scenario.transition_altitude_ft,
        }
    }
}

pub(crate) fn label_placement(
    anchor: Point<Pixels>,
    dimensions: Size<Pixels>,
    gap: Pixels,
    map: Bounds<Pixels>,
    occupied: &[Bounds<Pixels>],
) -> Option<Bounds<Pixels>> {
    if dimensions.height > map.size.height || dimensions.width > map.size.width {
        return None;
    }
    let vertical_margin = dimensions.height / 2.0;
    let y = anchor.y.clamp(
        map.origin.y + vertical_margin,
        map.bottom_right().y - vertical_margin,
    ) - vertical_margin;
    [anchor.x + gap, anchor.x - gap - dimensions.width]
        .into_iter()
        .map(|x| Bounds::new(point(x, y), dimensions))
        .find(|candidate| {
            map.contains(&candidate.origin)
                && map.contains(&candidate.bottom_right())
                && !occupied.iter().any(|other| candidate.intersects(other))
        })
}

pub(crate) fn dot_bounds(center: Point<Pixels>, radius: Pixels) -> Bounds<Pixels> {
    let diameter = radius * 2.0;
    Bounds::new(center - point(radius, radius), size(diameter, diameter))
}

pub(crate) fn polygon_bounds(points: &[Point<Pixels>], padding: Pixels) -> Bounds<Pixels> {
    let Some((&first, rest)) = points.split_first() else {
        return Bounds::default();
    };
    let mut min_x = first.x;
    let mut max_x = first.x;
    let mut min_y = first.y;
    let mut max_y = first.y;
    for &vertex in rest {
        min_x = min_x.min(vertex.x);
        max_x = max_x.max(vertex.x);
        min_y = min_y.min(vertex.y);
        max_y = max_y.max(vertex.y);
    }
    Bounds::new(
        point(min_x - padding, min_y - padding),
        size(
            (max_x - min_x) + padding * 2.0,
            (max_y - min_y) + padding * 2.0,
        ),
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use atc_shared::{
        aircraft::{
            AircraftState, FlightRuleType, LabelControlState, PendingTransfer, StudentStatus,
        },
        ground::GroundState,
        ids::{AircraftId, AtcCallsign},
        scenario::ScenarioFile,
    };
    use gpui::{point, px, size, Bounds};

    use super::{
        build_render_items, clamp_label_offset, control_accent_rgb, default_label_placement,
        format_label_altitude, grow_label_in_place, hit_test_label, leader_line_endpoints,
        placed_label_from_offset, AircraftHit, AircraftLabel, AircraftVisibilityPolicy, LabelDrag,
        LabelFont, LabelInteractionOutcome, LabelOffsetStore, LabelRow, LabelSurface,
        RenderedAircraftLabel, TrafficLayout, TrafficRenderItem, LABEL_DRAG_THRESHOLD_PX,
        LABEL_MAX_OFFSET_PX,
    };
    use crate::core::transfers::ControlVisualState;
    use crate::sector::{self, Sector};

    fn expanded_lines(item: &TrafficRenderItem<'_>) -> (String, String) {
        let label = item.label(true, atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT);
        let row = |index: usize| {
            label
                .rows
                .get(index)
                .map(|row| row.text.clone())
                .unwrap_or_default()
        };
        (row(0), row(1))
    }

    fn two_row_box(text_width: f32) -> gpui::Size<gpui::Pixels> {
        let row = |font| LabelRow {
            text: String::new(),
            font,
            wake: None,
        };
        AircraftLabel {
            surface: LabelSurface::Ground,
            compact: false,
            rows: vec![row(LabelFont::Primary), row(LabelFont::Secondary)],
        }
        .box_size(px(text_width))
    }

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
        sector::load(&manifest).unwrap()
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
            (StudentStatus::DepReady, Some("36R"), "EGLL 36R · RDY"),
            (StudentStatus::Lineup, Some("36R"), "EGLL 36R · LNUP"),
            (StudentStatus::Takeoff, Some("36R"), "EGLL 36R · TKOF"),
            (StudentStatus::TaxiIn, None, "EGLL · TXI"),
            (StudentStatus::Parked, Some("36R"), "EGLL 36R · PRKD"),
        ] {
            aircraft[0].student.status = status;
            aircraft[0].student.assigned_runway = runway.map(str::to_owned);
            let item = build_render_items(
                Some("UKBB"),
                airport,
                &aircraft,
                AircraftVisibilityPolicy::all(),
            )
            .next()
            .unwrap();
            let (first, second) = expanded_lines(&item);
            assert_eq!(
                (first.as_str(), second.as_str()),
                ("AUI101 B738/M", expected)
            );
        }
    }

    #[test]
    fn formats_departure_and_arrival_labels_with_scratchpad_transfer_and_omitted_values() {
        let sector = sector_with_stand();
        let mut aircraft = stand_scenario(&sector);
        let airport = &sector.airports[0];

        // Departure with scratchpad + transfer cue.
        aircraft[0].physical.ground_state = GroundState::TaxiOut;
        aircraft[0].flight_plan.departure_airfield = "UKBB".into();
        aircraft[0].flight_plan.destination_airfield = "EGLL".into();
        aircraft[0].student.status = StudentStatus::TaxiOut;
        aircraft[0].student.assigned_runway = Some("36R".into());
        aircraft[0].student.scratchpad = Some("HP B".into());
        aircraft[0].student.label_control = LabelControlState::Assumed;
        aircraft[0].student.pending_transfer = Some(PendingTransfer::Outbound {
            to_position: AtcCallsign::new("UKBB_1_TWR"),
        });
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(expanded_lines(&item).1, "EGLL 36R · TXO · HP B · →TWR1");

        // Departure with omitted ADES, runway, and status -> only scratchpad.
        aircraft[0].flight_plan.destination_airfield.clear();
        aircraft[0].student.assigned_runway = None;
        aircraft[0].student.status = StudentStatus::None;
        aircraft[0].student.pending_transfer = None;
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(expanded_lines(&item).1, "HP B");

        // Departure with every line-2 token omitted -> empty second line.
        aircraft[0].student.scratchpad = None;
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(expanded_lines(&item).1, "");

        // Arrival shows ADEP + RWY + STS + RMK + transfer cue.
        aircraft[0].physical.ground_state = GroundState::TaxiIn;
        aircraft[0].flight_plan.departure_airfield = "EPWA".into();
        aircraft[0].flight_plan.destination_airfield = "UKBB".into();
        aircraft[0].student.assigned_runway = Some("36R".into());
        aircraft[0].student.status = StudentStatus::TaxiIn;
        aircraft[0].student.scratchpad = Some("S103".into());
        aircraft[0].student.label_control = LabelControlState::Free;
        aircraft[0].student.pending_transfer = Some(PendingTransfer::Inbound {
            from_position: AtcCallsign::new("UKBB_1_TWR"),
        });
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(expanded_lines(&item).1, "EPWA 36R · TXI · S103 · ←TWR1");

        // Arrival with omitted ADEP falls back to destination ICAO, and supports Parked.
        aircraft[0].flight_plan.departure_airfield.clear();
        aircraft[0].student.status = StudentStatus::Parked;
        aircraft[0].student.scratchpad = None;
        aircraft[0].student.pending_transfer = None;
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(expanded_lines(&item).1, "UKBB 36R · PRKD");

        // An airborne arrival uses the airborne rows (SID or "—", then ground speed).
        aircraft[0].physical.ground_state = GroundState::Flight;
        aircraft[0].flight_plan.departure_airfield = "EDDF".into();
        aircraft[0].student.assigned_runway = Some("36L".into());
        aircraft[0].student.status = StudentStatus::None;
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(expanded_lines(&item).1, "KEDUB1D 000");

        // Arrival with both ADEP and ADES omitted still formats remaining tokens cleanly.
        aircraft[0].physical.ground_state = GroundState::Arrived;
        aircraft[0].flight_plan.departure_airfield.clear();
        aircraft[0].flight_plan.destination_airfield.clear();
        aircraft[0].student.assigned_runway = Some("36R".into());
        aircraft[0].student.scratchpad = Some("G12".into());
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(expanded_lines(&item).1, "36R · G12");
    }

    #[test]
    fn maps_label_control_and_transfer_states_to_accent_colors_and_line2_badges() {
        let free = control_accent_rgb(ControlVisualState::Free);
        let assumed = control_accent_rgb(ControlVisualState::Assumed);
        let inbound = control_accent_rgb(ControlVisualState::PendingInbound);
        let outbound = control_accent_rgb(ControlVisualState::PendingOutbound);
        let transferred = control_accent_rgb(ControlVisualState::Transferred);
        assert_ne!(free, assumed);
        assert_ne!(free, inbound);
        assert_ne!(assumed, inbound);
        assert_ne!(inbound, outbound);
        assert_eq!(outbound, transferred);

        let sector = sector_with_stand();
        let mut aircraft = stand_scenario(&sector);
        let airport = &sector.airports[0];
        aircraft[0].student.status = StudentStatus::Cleared;
        aircraft[0].student.assigned_runway = Some("36R".into());

        // PendingInbound -> amber accent + ←DEL badge.
        aircraft[0].student.label_control = LabelControlState::Free;
        aircraft[0].student.pending_transfer = Some(PendingTransfer::Inbound {
            from_position: AtcCallsign::new("UKBB_DEL"),
        });
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(item.accent_rgb, 0x00ff_c15c);
        assert_eq!(expanded_lines(&item).1, "EGLL 36R · CLR · ←DEL");

        // PendingOutbound -> cyan accent + →TWR1 badge.
        aircraft[0].student.label_control = LabelControlState::Assumed;
        aircraft[0].student.pending_transfer = Some(PendingTransfer::Outbound {
            to_position: AtcCallsign::new("UKBB_1_TWR"),
        });
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(item.accent_rgb, 0x0067_cde8);
        assert_eq!(expanded_lines(&item).1, "EGLL 36R · CLR · →TWR1");

        // Transferred -> cyan accent + →TWR1 badge.
        aircraft[0].student.label_control = LabelControlState::Transferred;
        aircraft[0].student.pending_transfer = None;
        aircraft[0].student.transferred_to = Some(AtcCallsign::new("UKBB_1_TWR"));
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();
        assert_eq!(item.accent_rgb, 0x0067_cde8);
        assert_eq!(expanded_lines(&item).1, "EGLL 36R · CLR · →TWR1");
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
                build_render_items(required, airport, &aircraft, AircraftVisibilityPolicy::all())
                    .count(),
                expected
            );
        }
    }

    #[test]
    fn build_render_items_hides_airborne_flight_aircraft_for_ground_visibility_policy() {
        let sector = sector_with_stand();
        let airport = &sector.airports[0];
        let ground = stand_scenario(&sector).pop().unwrap();
        let mut airborne = ground.clone();
        airborne.aircraft_id = AircraftId::new("ac_flight");
        airborne.callsign = "FLT999".into();
        airborne.physical.ground_state = GroundState::Flight;
        let traffic = [ground, airborne];

        let ground_ids: Vec<_> = build_render_items(
            Some("UKBB"),
            airport,
            &traffic,
            AircraftVisibilityPolicy::surface(),
        )
        .map(|item| item.aircraft_id().clone())
        .collect();
        assert_eq!(ground_ids, vec![AircraftId::new("ac_001")]);

        let instructor_ids: Vec<_> = build_render_items(
            Some("UKBB"),
            airport,
            &traffic,
            AircraftVisibilityPolicy::all(),
        )
        .map(|item| item.aircraft_id().clone())
        .collect();
        assert_eq!(
            instructor_ids,
            vec![AircraftId::new("ac_001"), AircraftId::new("ac_flight")]
        );

        let tower_ids: Vec<_> = build_render_items(
            Some("UKBB"),
            airport,
            &traffic,
            AircraftVisibilityPolicy::tower(Some(airport.reference_lon_lat)),
        )
        .map(|item| item.aircraft_id().clone())
        .collect();
        assert_eq!(
            tower_ids,
            vec![AircraftId::new("ac_001"), AircraftId::new("ac_flight")]
        );
    }

    #[test]
    fn projects_stand_resolved_aircraft_to_the_exact_stand_position() {
        let sector = sector_with_stand();
        let aircraft = stand_scenario(&sector);
        let airport = &sector.airports[0];
        let item = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .next()
        .unwrap();

        assert_eq!(item.position_m, airport.stands[0].position);
    }

    #[test]
    fn label_offset_store_clamps_extreme_and_non_finite_offsets_and_isolates_aircraft() {
        let mut store = LabelOffsetStore::default();
        let ac1 = AircraftId::new("ac_001");
        let ac2 = AircraftId::new("ac_002");

        let clamped = store.set(&ac1, [500.0, -900.0]);
        assert_eq!(clamped, [LABEL_MAX_OFFSET_PX, -LABEL_MAX_OFFSET_PX]);
        assert_eq!(
            store.get(&ac1),
            Some([LABEL_MAX_OFFSET_PX, -LABEL_MAX_OFFSET_PX])
        );
        assert_eq!(store.get(&ac2), None);

        assert_eq!(clamp_label_offset([f32::NAN, f32::INFINITY]), [0.0, 0.0]);
        assert_eq!(clamp_label_offset([-42.5, 18.0]), [-42.5, 18.0]);
    }

    #[test]
    fn placed_label_from_offset_tracks_moving_aircraft_and_clamps_to_viewport() {
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0)));
        let dims = two_row_box(120.0);
        let offset = [24.0, -56.0];

        let first = placed_label_from_offset(point(px(200.0), px(200.0)), offset, dims, map)
            .expect("label fits inside map");
        let second = placed_label_from_offset(point(px(340.0), px(260.0)), offset, dims, map)
            .expect("label still fits after aircraft moves");
        assert_eq!(second.origin.x - first.origin.x, px(140.0));
        assert_eq!(second.origin.y - first.origin.y, px(60.0));

        let edge = placed_label_from_offset(point(px(795.0), px(5.0)), [100.0, -100.0], dims, map)
            .expect("label near corner clamps inside viewport");
        assert!(edge.origin.x >= map.origin.x);
        assert!(edge.origin.y >= map.origin.y);
        assert!(edge.bottom_right().x <= map.bottom_right().x);
        assert!(edge.bottom_right().y <= map.bottom_right().y);
    }

    #[test]
    fn default_label_placement_falls_back_in_bounds_when_apron_is_crowded() {
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(300.0)));
        let anchor = Bounds::new(point(px(190.0), px(140.0)), size(px(20.0), px(20.0)));
        let dims = two_row_box(100.0);
        let placed = default_label_placement(anchor, dims, px(18.0), map, &[map])
            .expect("crowded apron should still produce a visible in-bounds label");
        assert!(map.contains(&placed.origin));
        assert!(map.contains(&placed.bottom_right()));
    }

    #[test]
    fn leader_line_endpoints_connect_aircraft_center_to_facing_label_edge() {
        let label = Bounds::new(point(px(100.0), px(100.0)), size(px(120.0), px(42.0)));

        // Aircraft directly left of label -> terminates on left edge (x = 100, y = 121).
        let (start, end) = leader_line_endpoints(point(px(50.0), px(121.0)), label).unwrap();
        assert_eq!(start, point(px(50.0), px(121.0)));
        assert!((f32::from(end.x) - 100.0).abs() < 1e-3);
        assert!((f32::from(end.y) - 121.0).abs() < 1e-3);

        // Aircraft directly below label -> terminates on bottom edge (x = 160, y = 142).
        let (_, end) = leader_line_endpoints(point(px(160.0), px(200.0)), label).unwrap();
        assert!((f32::from(end.x) - 160.0).abs() < 1e-3);
        assert!((f32::from(end.y) - 142.0).abs() < 1e-3);

        // Aircraft diagonally above-right -> terminates strictly on label perimeter.
        let (_, end) = leader_line_endpoints(point(px(280.0), px(40.0)), label).unwrap();
        let on_top = (f32::from(end.y) - 100.0).abs() < 1e-3
            && f32::from(end.x) >= 100.0
            && f32::from(end.x) <= 220.0;
        let on_right = (f32::from(end.x) - 220.0).abs() < 1e-3
            && f32::from(end.y) >= 100.0
            && f32::from(end.y) <= 142.0;
        assert!(
            on_top || on_right,
            "diagonal edge point {end:?} not on top/right perimeter"
        );

        // Aircraft inside or on border of label -> no leader line.
        assert!(leader_line_endpoints(point(px(160.0), px(121.0)), label).is_none());
        assert!(leader_line_endpoints(point(px(100.0), px(121.0)), label).is_none());
    }

    #[test]
    fn label_drag_distinguishes_click_from_drag_and_persists_only_target_aircraft() {
        let mut store = LabelOffsetStore::default();
        let ac1 = AircraftId::new("ac_001");
        let ac2 = AircraftId::new("ac_002");

        // Short click below threshold does not mutate stored offsets.
        let mut click = LabelDrag::begin(ac1.clone(), point(px(100.0), px(100.0)), [20.0, -30.0]);
        assert!(click
            .update(
                point(px(100.0 + LABEL_DRAG_THRESHOLD_PX - 1.0), px(100.0)),
                &mut store,
            )
            .is_none());
        assert!(!click.is_dragging());
        assert_eq!(store.get(&ac1), None);
        assert_eq!(
            click.finish(),
            LabelInteractionOutcome::Clicked(ac1.clone())
        );

        // Drag crossing threshold latches as Dragged and updates only ac1.
        let mut drag = LabelDrag::begin(ac1.clone(), point(px(100.0), px(100.0)), [20.0, -30.0]);
        let updated = drag
            .update(point(px(130.0), px(85.0)), &mut store)
            .expect("movement beyond threshold should update offset");
        assert!(drag.is_dragging());
        assert_eq!(updated, [50.0, -45.0]);
        assert_eq!(store.get(&ac1), Some([50.0, -45.0]));
        assert_eq!(store.get(&ac2), None);

        // Moving back near press origin keeps drag latched instead of turning into a click.
        let returned = drag
            .update(point(px(101.0), px(100.0)), &mut store)
            .expect("latched drag continues tracking");
        assert_eq!(returned, [21.0, -30.0]);
        assert_eq!(drag.finish(), LabelInteractionOutcome::Dragged(ac1));
    }

    #[test]
    fn hit_test_label_prefers_topmost_painted_label_and_scales_larger_typography() {
        assert_eq!(LabelFont::Primary.size_px(), 13.0);
        assert_eq!(LabelFont::Secondary.size_px(), 12.0);

        let dims = two_row_box(110.0);
        let lower = RenderedAircraftLabel {
            aircraft_id: AircraftId::new("ac_lower"),
            aircraft_center: point(px(100.0), px(100.0)),
            bounds: Bounds::new(point(px(120.0), px(100.0)), dims),
        };
        let upper = RenderedAircraftLabel {
            aircraft_id: AircraftId::new("ac_upper"),
            aircraft_center: point(px(140.0), px(120.0)),
            bounds: Bounds::new(point(px(150.0), px(110.0)), dims),
        };
        let labels = [lower, upper];

        assert_eq!(
            hit_test_label(&labels, point(px(160.0), px(120.0)))
                .map(|label| label.aircraft_id.as_str()),
            Some("ac_upper")
        );
        assert_eq!(
            hit_test_label(&labels, point(px(125.0), px(105.0)))
                .map(|label| label.aircraft_id.as_str()),
            Some("ac_lower")
        );
        assert!(hit_test_label(&labels, point(px(10.0), px(10.0))).is_none());
    }

    #[test]
    fn aircraft_hit_test_prefers_a_label_over_an_overlapping_silhouette() {
        use super::{AircraftHit, RenderedAircraftMarker, TrafficLayout, SILHOUETTE_VERTEX_COUNT};

        let label_id = AircraftId::new("label");
        let marker_id = AircraftId::new("marker");
        let vertex = |x, y| point(px(x), px(y));
        let mut vertices = [vertex(0.0, 0.0); SILHOUETTE_VERTEX_COUNT];
        vertices[..5].copy_from_slice(&[
            vertex(60.0, 25.0),
            vertex(65.0, 29.0),
            vertex(65.0, 35.0),
            vertex(55.0, 35.0),
            vertex(55.0, 29.0),
        ]);
        let layout = TrafficLayout {
            labels: vec![RenderedAircraftLabel {
                aircraft_id: label_id.clone(),
                aircraft_center: point(px(5.0), px(5.0)),
                bounds: Bounds::new(point(px(20.0), px(20.0)), size(px(39.0), px(20.0))),
            }],
            markers: vec![RenderedAircraftMarker {
                aircraft_id: marker_id.clone(),
                bounds: Bounds::new(point(px(55.0), px(25.0)), size(px(10.0), px(10.0))),
                vertices,
                vertex_count: 5,
            }],
            ..TrafficLayout::default()
        };
        assert!(matches!(
            layout.hit_test(point(px(58.0), px(30.0))),
            Some(AircraftHit::Label(label)) if label.aircraft_id == label_id
        ));
        assert!(matches!(
            layout.hit_test(point(px(63.0), px(30.0))),
            Some(AircraftHit::Silhouette(id)) if id == &marker_id
        ));
        assert!(layout.hit_test(point(px(80.0), px(80.0))).is_none());
        assert!(layout.hit_test(point(px(64.0), px(26.0))).is_none());
        assert!(matches!(
            layout.hit_test(point(px(60.0), px(25.0))),
            Some(AircraftHit::Silhouette(id)) if id == &marker_id
        ));
    }

    fn label_texts(label: &AircraftLabel) -> Vec<&str> {
        label.rows.iter().map(|row| row.text.as_str()).collect()
    }

    fn wake_letter(label: &AircraftLabel) -> &str {
        let row = &label.rows[0];
        &row.text[row.wake.clone().expect("first row marks the wake letter")]
    }

    #[test]
    fn ground_label_shows_callsign_wake_and_rules_and_expands_to_detail_on_hover() {
        let sector = sector_with_stand();
        let mut aircraft = stand_scenario(&sector);
        aircraft[0].student.status = StudentStatus::Cleared;
        aircraft[0].student.assigned_runway = Some("36R".into());
        let airport = &sector.airports[0];
        let item = build_render_items(None, airport, &aircraft, AircraftVisibilityPolicy::all())
            .next()
            .unwrap();

        let collapsed = item.label(false, 4_000);
        assert_eq!(collapsed.surface, LabelSurface::Ground);
        assert!(!collapsed.compact);
        assert_eq!(label_texts(&collapsed), ["AUI101 M I"]);
        assert_eq!(wake_letter(&collapsed), "M");

        let expanded = item.label(true, 4_000);
        assert_eq!(expanded.surface, LabelSurface::Ground);
        assert_eq!(label_texts(&expanded), ["AUI101 B738/M", "EGLL 36R · CLR"]);
        assert_eq!(wake_letter(&expanded), "M");

        aircraft[0].flight_plan.flight_rules = FlightRuleType::Vfr;
        let item = build_render_items(None, airport, &aircraft, AircraftVisibilityPolicy::all())
            .next()
            .unwrap();
        assert_eq!(label_texts(&item.label(false, 4_000)), ["AUI101 M V"]);
    }

    #[test]
    fn airborne_label_is_compact_by_default_and_expands_to_speed_altitude_and_scratchpad() {
        let sector = sector_with_stand();
        let mut aircraft = stand_scenario(&sector);
        let physical = &mut aircraft[0].physical;
        physical.ground_state = GroundState::Flight;
        physical.altitude_ft = 3_240.0;
        physical.vertical_speed_fpm = 1_800.0;
        physical.ground_speed_kt = 164.6;
        aircraft[0].student.assigned_sid = Some(" LAMET1B ".into());
        aircraft[0].student.scratchpad = Some("DCT".into());
        let airport = &sector.airports[0];
        let item = build_render_items(None, airport, &aircraft, AircraftVisibilityPolicy::all())
            .next()
            .unwrap();

        let collapsed = item.label(false, 4_000);
        assert_eq!(collapsed.surface, LabelSurface::Airborne);
        assert!(collapsed.compact);
        assert_eq!(label_texts(&collapsed), ["AUI101 M I", "LAMET1B 032+"]);
        assert_eq!(
            collapsed
                .rows
                .iter()
                .map(|row| row.font)
                .collect::<Vec<_>>(),
            [LabelFont::CompactPrimary, LabelFont::CompactSecondary]
        );

        let expanded = item.label(true, 4_000);
        assert_eq!(expanded.surface, LabelSurface::Airborne);
        assert!(!expanded.compact);
        assert_eq!(
            label_texts(&expanded),
            ["AUI101 M", "LAMET1B 165", "032+ · DCT"]
        );
        assert_eq!(wake_letter(&expanded), "M");
        assert!(
            collapsed.box_size(px(80.0)).height < expanded.box_size(px(80.0)).height,
            "the default airborne label is smaller than the hover label"
        );

        aircraft[0].student.assigned_sid = None;
        aircraft[0].student.scratchpad = None;
        aircraft[0].physical.ground_speed_kt = 95.0;
        aircraft[0].physical.vertical_speed_fpm = 0.0;
        let item = build_render_items(None, airport, &aircraft, AircraftVisibilityPolicy::all())
            .next()
            .unwrap();
        assert_eq!(label_texts(&item.label(false, 4_000))[1], "— 032");
        assert_eq!(label_texts(&item.label(true, 4_000))[1..], ["— 095", "032"]);
    }

    #[test]
    fn tower_map_labels_transition_across_takeoff_landing_go_around_and_preserve_transfers() {
        let sector = sector_with_stand();
        let mut aircraft = stand_scenario(&sector);
        let airport = &sector.airports[0];
        let tower = AircraftVisibilityPolicy::tower(Some(airport.reference_lon_lat));

        aircraft[0].student.assigned_sid = Some("KEDUB1D".into());
        aircraft[0].student.assigned_runway = Some("36R".into());
        aircraft[0].student.scratchpad = Some("RWY36R".into());
        aircraft[0].student.label_control = LabelControlState::Assumed;
        aircraft[0].student.pending_transfer = Some(PendingTransfer::Outbound {
            to_position: AtcCallsign::new("UKBB_APP"),
        });

        // Ground before takeoff -> Ground surface label with transfer badge.
        aircraft[0].physical.ground_state = GroundState::DepReady;
        let ground_item = build_render_items(Some("UKBB"), airport, &aircraft, tower)
            .next()
            .unwrap();
        let ground_expanded = ground_item.label(true, 4_000);
        assert_eq!(ground_expanded.surface, LabelSurface::Ground);
        assert!(label_texts(&ground_expanded)[1].contains("→APP"));

        // Airborne climb-out -> Airborne surface label retaining scratchpad and transfer badge.
        aircraft[0].physical.ground_state = GroundState::Flight;
        aircraft[0].physical.altitude_ft = 1_500.0;
        aircraft[0].physical.vertical_speed_fpm = 2_000.0;
        aircraft[0].physical.ground_speed_kt = 180.0;
        let climb_item = build_render_items(Some("UKBB"), airport, &aircraft, tower)
            .next()
            .unwrap();
        let climb_expanded = climb_item.label(true, 4_000);
        assert_eq!(climb_expanded.surface, LabelSurface::Airborne);
        assert_eq!(
            label_texts(&climb_expanded),
            ["AUI101 M", "KEDUB1D 180", "015+ · RWY36R · →APP"]
        );

        // Approach descent -> Go-around flips trend from '-' to '+' without dropping transfer badge.
        aircraft[0].student.scratchpad = None;
        aircraft[0].student.pending_transfer = Some(PendingTransfer::Inbound {
            from_position: AtcCallsign::new("UKBB_APP"),
        });
        aircraft[0].physical.altitude_ft = 1_200.0;
        aircraft[0].physical.vertical_speed_fpm = -700.0;
        let descent_item = build_render_items(Some("UKBB"), airport, &aircraft, tower)
            .next()
            .unwrap();
        assert_eq!(
            label_texts(&descent_item.label(true, 4_000))[2],
            "012- · ←APP"
        );

        aircraft[0].physical.vertical_speed_fpm = 1_400.0;
        let go_around_item = build_render_items(Some("UKBB"), airport, &aircraft, tower)
            .next()
            .unwrap();
        assert_eq!(
            label_texts(&go_around_item.label(true, 4_000))[2],
            "012+ · ←APP"
        );

        // Touchdown -> switches back to Ground surface label cleanly.
        aircraft[0].physical.ground_state = GroundState::Arrived;
        aircraft[0].physical.altitude_ft = 0.0;
        aircraft[0].physical.vertical_speed_fpm = 0.0;
        let landed_item = build_render_items(Some("UKBB"), airport, &aircraft, tower)
            .next()
            .unwrap();
        assert_eq!(landed_item.label(false, 4_000).surface, LabelSurface::Ground);
    }

    #[test]
    fn airborne_altitude_uses_hundreds_flight_level_and_trend_threshold() {
        assert_eq!(format_label_altitude(3_240.0, 1_800.0, 4_000), "032+");
        assert_eq!(format_label_altitude(1_500.0, -900.0, 4_000), "015-");
        assert_eq!(format_label_altitude(2_000.0, 100.0, 4_000), "020");
        assert_eq!(format_label_altitude(2_000.0, -100.0, 4_000), "020");
        assert_eq!(format_label_altitude(3_990.0, 0.0, 4_000), "040");
        assert_eq!(format_label_altitude(4_000.0, 0.0, 4_000), "F040");
        assert_eq!(format_label_altitude(9_000.0, 500.0, 6_000), "F090+");
        assert_eq!(format_label_altitude(5_000.0, 0.0, 6_000), "050");
        assert_eq!(format_label_altitude(f32::NAN, 0.0, 4_000), "000");
        assert_eq!(format_label_altitude(-50.0, 0.0, 4_000), "000");
    }

    #[test]
    fn hovered_label_grows_from_its_origin_and_stays_inside_the_map() {
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(300.0)));
        let placed = Bounds::new(point(px(100.0), px(80.0)), size(px(70.0), px(26.0)));
        let grown = grow_label_in_place(placed, size(px(120.0), px(58.0)), map);
        assert_eq!(grown.origin, placed.origin);
        assert_eq!(grown.size, size(px(120.0), px(58.0)));

        let at_edge = Bounds::new(point(px(330.0), px(274.0)), size(px(70.0), px(26.0)));
        let grown = grow_label_in_place(at_edge, size(px(120.0), px(58.0)), map);
        assert_eq!(grown.bottom_right(), map.bottom_right());
    }

    #[test]
    fn hover_follows_the_label_or_silhouette_under_the_cursor_and_clears_off_the_map() {
        let mut layout = TrafficLayout::default();
        layout.labels.push(RenderedAircraftLabel {
            aircraft_id: AircraftId::new("ac_label"),
            aircraft_center: point(px(10.0), px(10.0)),
            bounds: Bounds::new(point(px(100.0), px(100.0)), size(px(60.0), px(26.0))),
        });
        let mut vertices =
            [point(px(0.0), px(0.0)); crate::core::silhouettes::SILHOUETTE_VERTEX_COUNT];
        vertices[..4].copy_from_slice(&[
            point(px(0.0), px(0.0)),
            point(px(20.0), px(0.0)),
            point(px(20.0), px(20.0)),
            point(px(0.0), px(20.0)),
        ]);
        layout.markers.push(super::RenderedAircraftMarker {
            aircraft_id: AircraftId::new("ac_marker"),
            bounds: Bounds::new(point(px(0.0), px(0.0)), size(px(20.0), px(20.0))),
            vertices,
            vertex_count: 4,
        });

        assert!(layout.update_hover(Some(point(px(110.0), px(110.0)))));
        assert_eq!(layout.hovered, Some(AircraftId::new("ac_label")));
        assert!(!layout.update_hover(Some(point(px(120.0), px(112.0)))));

        assert!(layout.update_hover(Some(point(px(10.0), px(10.0)))));
        assert_eq!(layout.hovered, Some(AircraftId::new("ac_marker")));
        assert!(matches!(
            layout.hit_test(point(px(10.0), px(10.0))),
            Some(AircraftHit::Silhouette(_))
        ));

        assert!(layout.update_hover(Some(point(px(300.0), px(300.0)))));
        assert_eq!(layout.hovered, None);
        layout.hovered = Some(AircraftId::new("ac_label"));
        assert!(layout.update_hover(None));
        assert_eq!(layout.hovered, None);
    }

    #[test]
    fn one_minute_movement_vector_only_applies_to_airborne_aircraft() {
        let sector = sector_with_stand();
        let airport = &sector.airports[0];
        let mut aircraft = stand_scenario(&sector);
        let mut ground = aircraft[0].clone();
        ground.aircraft_id = AircraftId::new("ac_gnd");
        ground.callsign = "AUI101".into();

        aircraft[0].physical.ground_state = GroundState::Flight;
        aircraft[0].physical.movement_mode = super::MovementMode::Airborne;
        aircraft[0].physical.heading_deg = 90.0;
        aircraft[0].physical.ground_speed_kt = 180.0;

        ground.physical.ground_state = GroundState::TaxiOut;
        ground.physical.movement_mode = super::MovementMode::Taxiing;
        ground.physical.heading_deg = 90.0;
        ground.physical.ground_speed_kt = 15.0;
        aircraft.push(ground);

        let items: Vec<_> = build_render_items(
            Some("UKBB"),
            airport,
            &aircraft,
            AircraftVisibilityPolicy::all(),
        )
        .collect();
        assert_eq!(items.len(), 2);

        // 180 kt for 1 minute = 3.0 NM = 5,556 m due East.
        let end = items[0]
            .one_minute_vector_end_m()
            .expect("airborne aircraft must have 1-minute movement vector");
        assert!(((end[0] - items[0].position_m[0]) - 5_556.0).abs() < 1e-6);
        assert!((end[1] - items[0].position_m[1]).abs() < 1e-6);

        // Taxiing ground aircraft must not show a 1-minute airborne vector.
        assert!(items[1].one_minute_vector_end_m().is_none());
    }
}

#[cfg(test)]
mod label_layout_tests {
    use super::*;
    #[test]
    fn labels_fit_on_either_side_and_never_overlap() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let anchor = point(px(65.), px(25.));
        let dimensions = size(px(24.), px(12.));
        let pick = |occupied: &[Bounds<Pixels>]| {
            label_placement(anchor, dimensions, px(4.), map, occupied)
        };
        let right = pick(&[]).unwrap();
        assert_eq!(right.origin.x, px(69.));
        let left = pick(&[right]).unwrap();
        assert_eq!(left.origin.x, px(37.));
        assert!(pick(&[right, left]).is_none());
        let edge = point(px(96.), px(25.));
        assert_eq!(
            label_placement(edge, dimensions, px(4.), map, &[])
                .unwrap()
                .origin
                .x,
            px(68.)
        );
        let top = point(px(20.), px(1.));
        let top_label = label_placement(top, dimensions, px(4.), map, &[]).unwrap();
        assert_eq!(top_label.origin.y, px(0.));
        let bottom = point(px(20.), px(99.));
        let bottom_label = label_placement(bottom, dimensions, px(4.), map, &[]).unwrap();
        assert_eq!(bottom_label.bottom_right().y, px(100.));
        assert!(label_placement(top, size(px(101.), px(12.)), px(4.), map, &[]).is_none());
    }

    #[test]
    fn traffic_labels_place_adjacent_parked_aircraft_without_overlapping() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let anchors = [
            dot_bounds(point(px(442.), px(300.)), px(4.)),
            dot_bounds(point(px(421.), px(300.)), px(4.)),
            dot_bounds(point(px(400.), px(300.)), px(4.)),
        ];
        let dimensions = size(px(96.), px(28.));
        let mut occupied = anchors.to_vec();

        let mut placed = Vec::new();
        for anchor in anchors {
            let label = default_label_placement(anchor, dimensions, px(3.), map, &occupied)
                .expect("adjacent parked aircraft should each receive a non-overlapping label");
            for existing in &occupied {
                assert!(!label.intersects(existing));
            }
            occupied.push(label);
            placed.push(label);
        }
        assert_eq!(placed.len(), 3);
    }

    #[test]
    fn traffic_label_clears_large_zoomed_in_silhouette_bounds() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let b77w_bounds = Bounds::new(point(px(363.), px(267.)), size(px(74.), px(66.)));
        let label = default_label_placement(
            b77w_bounds,
            size(px(108.), px(28.)),
            px(4.),
            map,
            &[b77w_bounds],
        )
        .expect("zoomed-in heavy silhouette should still place a non-overlapping label");
        assert!(!label.intersects(&b77w_bounds));
    }
}
