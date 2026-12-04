use super::{
    anchors::pushback_headings,
    context_menu::popover_offset,
    role::{InstructorInteraction, InteractionMode},
};
use crate::sector::Anchor;
use atc_shared::{ids::AircraftId, protocol::TrainerCommand, GroundAnchorId};
use gpui::{px, size, Bounds, Pixels, Point, SharedString};
use std::fmt::Write as _;

pub(crate) const HEADING_WIDTH: Pixels = px(52.0);
pub(crate) const HEADING_HEIGHT: Pixels = px(28.0);
pub(crate) const HEADING_GAP: Pixels = px(4.0);
pub(crate) const HEADING_HEADER: Pixels = px(25.0);
pub(crate) const HEADING_PADDING: Pixels = px(6.0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushbackTarget {
    index: usize,
    header: SharedString,
    headings: Vec<(u16, SharedString)>,
}

impl PushbackTarget {
    #[must_use]
    fn new(index: usize, anchor: &Anchor, sorted_headings: Vec<u16>) -> Self {
        const HEADER_SUFFIX: &str = " · Heading";
        let mut header = String::with_capacity(anchor.id.len() + HEADER_SUFFIX.len());
        header.push_str(&anchor.id);
        header.push_str(HEADER_SUFFIX);

        let mut headings = Vec::with_capacity(sorted_headings.len());
        for heading in sorted_headings {
            // 3 ASCII digits plus the 2-byte UTF-8 degree sign.
            let mut label = String::with_capacity(5);
            let _ = write!(label, "{heading:03}°");
            headings.push((heading, SharedString::from(label)));
        }

        Self {
            index,
            header: SharedString::from(header),
            headings,
        }
    }
}

impl InstructorInteraction {
    #[must_use]
    pub(crate) const fn pushback_selection(&self) -> Option<(&AircraftId, bool)> {
        match (&self.mode, self.selected_aircraft.as_ref()) {
            (InteractionMode::PickPushback { with_startup, .. }, Some(aircraft_id)) => {
                Some((aircraft_id, *with_startup))
            }
            _ => None,
        }
    }

    #[must_use]
    #[cfg(test)]
    pub(crate) const fn has_pushback_target(&self) -> bool {
        self.pushback_target().is_some()
    }

    #[must_use]
    pub(crate) const fn pushback_target_index(&self) -> Option<usize> {
        match self.pushback_target() {
            Some(target) => Some(target.index),
            None => None,
        }
    }

    #[must_use]
    pub(crate) const fn pushback_target(&self) -> Option<&PushbackTarget> {
        match &self.mode {
            InteractionMode::PickPushback {
                target: Some(target),
                ..
            } => Some(target),
            _ => None,
        }
    }

    pub(crate) fn dismiss_pushback_target(&mut self) -> bool {
        let InteractionMode::PickPushback { target, .. } = &mut self.mode else {
            return false;
        };
        target.take().is_some()
    }

    pub(crate) fn cancel_pushback(&mut self) -> bool {
        if !matches!(self.mode, InteractionMode::PickPushback { .. }) {
            return false;
        }
        self.mode = InteractionMode::Idle;
        true
    }

    #[must_use]
    pub(crate) fn pick_pushback_target(
        &mut self,
        index: usize,
        anchor: &Anchor,
    ) -> Option<TrainerCommand> {
        let (aircraft_id, with_startup) = self.pushback_selection()?;
        let mut headings = pushback_headings(anchor);
        let first = headings.next()?;
        let Some(second) = headings.next() else {
            let command = start_pushback(aircraft_id, anchor, first, with_startup);
            self.cancel_pushback();
            return Some(command);
        };
        let mut sorted = Vec::with_capacity(anchor.capabilities.len());
        sorted.push(first);
        sorted.push(second);
        sorted.extend(headings);
        sorted.sort_unstable();
        self.mode = InteractionMode::PickPushback {
            with_startup,
            target: Some(Box::new(PushbackTarget::new(index, anchor, sorted))),
        };
        None
    }

    #[must_use]
    pub(crate) fn choose_pushback_heading(
        &mut self,
        anchor: &Anchor,
        facing_deg: u16,
    ) -> Option<TrainerCommand> {
        self.pushback_target()?;
        let (aircraft_id, with_startup) = self.pushback_selection()?;
        if !pushback_headings(anchor).any(|heading| heading == facing_deg) {
            return None;
        }
        let command = start_pushback(aircraft_id, anchor, facing_deg, with_startup);
        self.cancel_pushback();
        Some(command)
    }
}

#[must_use]
fn start_pushback(
    aircraft_id: &AircraftId,
    anchor: &Anchor,
    facing_deg: u16,
    with_startup: bool,
) -> TrainerCommand {
    TrainerCommand::StartPushback {
        aircraft_id: aircraft_id.clone(),
        anchor_id: GroundAnchorId::new(anchor.id.as_str()),
        facing_deg,
        with_startup,
    }
}

#[must_use]
fn heading_popover_bounds(
    center: Point<Pixels>,
    map: Bounds<Pixels>,
    heading_count: usize,
) -> Option<Bounds<Pixels>> {
    map.contains(&center)
        .then(|| heading_layout(center, map, heading_count))
}

#[must_use]
fn heading_layout(
    center: Point<Pixels>,
    map: Bounds<Pixels>,
    heading_count: usize,
) -> Bounds<Pixels> {
    let borders = px(2.0);
    let sides = HEADING_PADDING * 2.0 + borders;
    let step = HEADING_WIDTH + HEADING_GAP;
    // The catalog contains at most one entry per degree.
    let count = u16::try_from(heading_count.max(1)).unwrap_or(u16::MAX);
    let fitting_columns = (1..=4)
        .rfind(|&columns| {
            f32::from(map.size.width - sides + HEADING_GAP) / f32::from(step) >= f32::from(columns)
        })
        .unwrap_or(1);
    let columns = fitting_columns.min(count);
    let rows = count.div_ceil(columns);
    let dimensions = size(
        (f32::from(columns) * step - HEADING_GAP + sides).min(map.size.width),
        ((HEADING_HEIGHT + HEADING_GAP) * f32::from(rows) - HEADING_GAP + HEADING_HEADER + sides)
            .min(map.size.height),
    );
    Bounds::new(popover_offset(center, map, dimensions), dimensions)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsideClickButton {
    Left,
    Right,
    Other,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OutsideClickOutcome {
    pub changed: bool,
    pub stop_propagation: bool,
}

impl InstructorInteraction {
    pub(crate) fn handle_pushback_popover_outside_click(
        &mut self,
        in_map: bool,
        button: OutsideClickButton,
        hit_pushback_anchor: Option<usize>,
    ) -> OutsideClickOutcome {
        if !in_map {
            return OutsideClickOutcome {
                changed: self.cancel_pushback(),
                stop_propagation: false,
            };
        }
        if button == OutsideClickButton::Right {
            return OutsideClickOutcome::default();
        }
        let switching = button == OutsideClickButton::Left
            && hit_pushback_anchor.is_some_and(|index| Some(index) != self.pushback_target_index());
        let changed = self.dismiss_pushback_target();
        OutsideClickOutcome {
            changed,
            stop_propagation: changed && !switching,
        }
    }
}

#[derive(Debug)]
pub(crate) struct PushbackPopoverProps<'a> {
    pub bounds: Bounds<Pixels>,
    pub header: SharedString,
    pub headings: &'a [(u16, SharedString)],
    pub target_index: usize,
}

pub(crate) fn pushback_popover(
    interaction: &InstructorInteraction,
    center: Point<Pixels>,
    map: Bounds<Pixels>,
) -> Option<PushbackPopoverProps<'_>> {
    interaction.pushback_selection()?;
    let target = interaction.pushback_target()?;
    Some(PushbackPopoverProps {
        bounds: heading_popover_bounds(center, map, target.headings.len())?,
        header: target.header.clone(),
        headings: &target.headings,
        target_index: target.index,
    })
}
#[cfg(test)]
mod tests {
    use atc_shared::{
        ids::AircraftId, protocol::TrainerCommand, AnchorCapability, AnchorSpeedClass,
    };
    use gpui::{point, px, size, Bounds};

    use super::{heading_layout, heading_popover_bounds, InstructorInteraction, InteractionMode};
    use crate::core::anchors::{map_anchor_at, pushback_headings, supports_pushback, AnchorFilter};
    use crate::sector::Anchor;

    fn anchor(headings: &[u16]) -> Anchor {
        Anchor {
            id: "PB-101".into(),
            lat_deg: 0.0,
            lon_deg: 0.0,
            position: [0.0; 2],
            speed_class: AnchorSpeedClass::Standard,
            capabilities: std::iter::once(AnchorCapability::Taxi)
                .chain(
                    headings
                        .iter()
                        .copied()
                        .map(AnchorCapability::PushbackFacing),
                )
                .collect(),
        }
    }

    fn picking(with_startup: bool) -> InstructorInteraction {
        InstructorInteraction {
            selected_aircraft: Some(AircraftId::new("ac_001")),
            mode: InteractionMode::pick_pushback(with_startup),
            ..Default::default()
        }
    }

    fn assert_command(command: Option<&TrainerCommand>, facing: u16, startup: bool) {
        assert!(
            matches!(
                command,
                Some(TrainerCommand::StartPushback {
                    aircraft_id,
                    anchor_id,
                    facing_deg,
                    with_startup,
                }) if aircraft_id.as_str() == "ac_001"
                    && anchor_id.as_str() == "PB-101"
                    && *facing_deg == facing
                    && *with_startup == startup
            ),
            "unexpected command: {command:?}"
        );
    }

    #[test]
    fn only_pushback_capabilities_supply_headings() {
        assert!(!supports_pushback(&anchor(&[])));
        assert_eq!(pushback_headings(&anchor(&[])).next(), None);
        assert!(supports_pushback(&anchor(&[270, 0, 90])));
        assert_eq!(
            pushback_headings(&anchor(&[270, 0, 90])).collect::<Vec<_>>(),
            [270, 0, 90]
        );
    }

    #[test]
    fn pushback_hit_testing_skips_a_closer_taxi_only_anchor() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let mut taxi_only = anchor(&[]);
        taxi_only.position = [20., 20.];
        let mut pushback = anchor(&[90]);
        pushback.position = [26., 20.];
        let anchors = [taxi_only, pushback];
        let project = |position| crate::core::camera::pixel_point(gpui::Point::default(), position);
        let cursor = point(px(20.), px(20.));
        assert_eq!(
            map_anchor_at(&anchors, project, cursor, map, AnchorFilter::All),
            Some(0)
        );
        assert_eq!(
            map_anchor_at(&anchors, project, cursor, map, AnchorFilter::PushbackOnly),
            Some(1)
        );
        assert_eq!(
            map_anchor_at(
                &anchors[..1],
                project,
                cursor,
                map,
                AnchorFilter::PushbackOnly
            ),
            None
        );
    }

    #[test]
    fn one_heading_dispatches_immediately_and_exits_picking() {
        for startup in [false, true] {
            let mut interaction = picking(startup);
            assert_command(
                interaction.pick_pushback_target(2, &anchor(&[90])).as_ref(),
                90,
                startup,
            );
            assert_eq!(interaction.mode, InteractionMode::Idle);
            assert!(!interaction.has_pushback_target());
        }
    }

    #[test]
    fn taxi_only_anchor_cannot_open_or_dispatch_pushback() {
        let mut interaction = picking(false);
        assert!(interaction.pick_pushback_target(0, &anchor(&[])).is_none());
        assert_eq!(interaction.mode, InteractionMode::pick_pushback(false));
        assert!(!interaction.has_pushback_target());
    }

    #[test]
    fn multiple_headings_wait_for_an_advertised_choice() {
        for startup in [false, true] {
            let mut interaction = picking(startup);
            let target = anchor(&[270, 90]);
            assert!(interaction.pick_pushback_target(2, &target).is_none());
            let active = interaction
                .pushback_target()
                .expect("multi-heading target opens heading picker");
            assert_eq!(active.index, 2);
            assert_eq!(active.header.as_ref(), "PB-101 · Heading");
            let labels: Vec<_> = active
                .headings
                .iter()
                .map(|(deg, label)| (*deg, label.as_ref()))
                .collect();
            assert_eq!(labels, [(90, "090°"), (270, "270°")]);
            assert!(interaction.choose_pushback_heading(&target, 180).is_none());
            assert_command(
                interaction.choose_pushback_heading(&target, 270).as_ref(),
                270,
                startup,
            );
            assert_eq!(interaction.mode, InteractionMode::Idle);
            assert!(!interaction.has_pushback_target());
        }
    }

    #[test]
    fn canceling_pushback_clears_mode_and_target_while_keeping_selection() {
        let mut interaction = picking(true);
        let target = anchor(&[90, 270]);
        assert!(interaction.pick_pushback_target(2, &target).is_none());
        assert!(interaction.cancel_pushback());
        assert_eq!(interaction.mode, InteractionMode::Idle);
        assert!(!interaction.has_pushback_target());
        assert!(interaction.choose_pushback_heading(&target, 90).is_none());
        assert_eq!(
            interaction.selected_aircraft,
            Some(AircraftId::new("ac_001"))
        );
    }

    #[test]
    fn cancel_pushback_leaves_idle_and_route_modes_untouched() {
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(AircraftId::new("ac_001")),
            mode: InteractionMode::Idle,
            ..Default::default()
        };
        assert!(!interaction.cancel_pushback());
        assert_eq!(interaction.mode, InteractionMode::Idle);

        interaction.mode = InteractionMode::PickRoute;
        assert!(!interaction.cancel_pushback());
        assert_eq!(interaction.mode, InteractionMode::PickRoute);
    }

    #[test]
    fn dismissing_heading_target_returns_to_anchor_picking_and_allows_switching() {
        let mut interaction = picking(true);
        let first = anchor(&[90, 270]);
        let mut second = anchor(&[180]);
        second.id = "PB-102".into();

        assert!(!interaction.dismiss_pushback_target());
        assert!(interaction.pick_pushback_target(1, &first).is_none());
        assert_eq!(interaction.pushback_target_index(), Some(1));

        assert!(interaction.dismiss_pushback_target());
        assert_eq!(interaction.pushback_target_index(), None);
        assert_eq!(interaction.mode, InteractionMode::pick_pushback(true));
        assert!(!interaction.dismiss_pushback_target());

        let command = interaction.pick_pushback_target(2, &second);
        assert!(
            matches!(
                &command,
                Some(TrainerCommand::StartPushback {
                    aircraft_id,
                    anchor_id,
                    facing_deg: 180,
                    with_startup: true,
                }) if aircraft_id.as_str() == "ac_001" && anchor_id.as_str() == "PB-102"
            ),
            "unexpected command: {command:?}"
        );
        assert_eq!(interaction.mode, InteractionMode::Idle);
    }

    #[test]
    fn heading_popover_hides_when_anchor_is_outside_map_viewport() {
        let map = Bounds::new(point(px(130.), px(64.)), size(px(500.), px(300.)));
        assert!(heading_popover_bounds(point(px(200.), px(150.)), map, 2).is_some());
        for offscreen in [
            point(px(129.), px(150.)),
            point(px(631.), px(150.)),
            point(px(200.), px(63.)),
            point(px(200.), px(365.)),
        ] {
            assert_eq!(heading_popover_bounds(offscreen, map, 2), None);
        }
    }

    #[test]
    fn heading_picker_stays_inside_all_edges_and_short_viewports() {
        for map in [
            Bounds::new(point(px(130.), px(64.)), size(px(500.), px(300.))),
            Bounds::new(point(px(130.), px(64.)), size(px(90.), px(64.))),
            Bounds::default(),
        ] {
            for count in [0, 2, 12] {
                for cursor in [
                    map.origin,
                    map.top_right(),
                    map.bottom_left(),
                    map.bottom_right(),
                ] {
                    let popup = heading_layout(cursor, map, count);
                    assert!(popup.left() >= px(0.) && popup.top() >= px(0.));
                    assert!(popup.right() <= map.size.width);
                    assert!(popup.bottom() <= map.size.height);
                }
            }
        }
    }

    #[test]
    fn outside_click_controls_heading_switching_and_map_propagation() {
        use super::OutsideClickButton::{Left, Other, Right};
        for (in_map, button, hit, changed, consumed, mode_active, target_active) in [
            (false, Left, None, true, false, false, false),
            (true, Right, None, false, false, true, true),
            (true, Left, Some(2), true, true, true, false),
            (true, Left, None, true, true, true, false),
            (true, Left, Some(3), true, false, true, false),
            (true, Other, Some(3), true, true, true, false),
        ] {
            let mut interaction = picking(true);
            assert!(interaction
                .pick_pushback_target(2, &anchor(&[90, 180]))
                .is_none());
            let outcome = interaction.handle_pushback_popover_outside_click(in_map, button, hit);
            assert_eq!(
                (outcome.changed, outcome.stop_propagation),
                (changed, consumed)
            );
            assert_eq!(interaction.pushback_selection().is_some(), mode_active);
            assert_eq!(interaction.has_pushback_target(), target_active);
        }
    }

    #[test]
    fn heading_popover_only_projects_a_visible_selected_target() {
        let mut interaction = picking(false);
        let map = Bounds::new(point(px(10.), px(10.)), size(px(140.), px(100.)));
        let center = map.bottom_right() - point(px(1.), px(1.));
        assert!(super::pushback_popover(&interaction, center, map).is_none());
        assert!(interaction
            .pick_pushback_target(2, &anchor(&[180, 90]))
            .is_none());
        let props = super::pushback_popover(&interaction, center, map).unwrap();
        assert_eq!(props.target_index, 2);
        assert_eq!(props.headings[0].1, "090°");
        assert!(props.bounds.bottom_right().x <= map.size.width);
        assert!(props.bounds.bottom_right().y <= map.size.height);
        assert!(super::pushback_popover(&interaction, point(px(0.), px(0.)), map).is_none());
    }
}
