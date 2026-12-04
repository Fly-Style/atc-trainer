use std::fmt::Write as _;

use atc_shared::{ids::AircraftId, protocol::TrainerCommand, AnchorCapability, GroundAnchorId};
use gpui::{
    div, px, rgb, size, Bounds, Context, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled,
};

use super::{
    context_menu::popover_offset, hovered_anchor, project_map_point, selected_airport, viewport,
    visible_anchors, Airport, Anchor, InstructorInteraction, InteractionMode, SectorViewer,
    ANCHOR_HOVERED, BORDER, MUTED, PANEL, SELECTED,
};

const HEADING_WIDTH: Pixels = px(52.0);
const HEADING_HEIGHT: Pixels = px(28.0);
const HEADING_GAP: Pixels = px(4.0);
const HEADING_HEADER: Pixels = px(25.0);
const HEADING_PADDING: Pixels = px(6.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum AnchorFilter {
    All,
    PushbackOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PushbackTarget {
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

pub(super) fn pushback_headings(anchor: &Anchor) -> impl Iterator<Item = u16> + '_ {
    anchor
        .capabilities
        .iter()
        .filter_map(|capability| match *capability {
            AnchorCapability::PushbackFacing(heading) => Some(heading),
            AnchorCapability::Taxi => None,
        })
}

#[must_use]
pub(super) fn supports_pushback(anchor: &Anchor) -> bool {
    pushback_headings(anchor).next().is_some()
}

#[must_use]
pub(super) fn map_anchor_at(
    anchors: &[Anchor],
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    cursor: Point<Pixels>,
    bounds: Bounds<Pixels>,
    filter: AnchorFilter,
) -> Option<usize> {
    hovered_anchor(
        anchors
            .iter()
            .enumerate()
            .filter(|(_, anchor)| match filter {
                AnchorFilter::All => true,
                AnchorFilter::PushbackOnly => supports_pushback(anchor),
            })
            .map(|(index, anchor)| (index, project(anchor.position))),
        cursor,
        bounds,
    )
}

impl InstructorInteraction {
    #[must_use]
    pub(super) const fn pushback_selection(&self, is_student: bool) -> Option<(&AircraftId, bool)> {
        if is_student {
            return None;
        }
        match (&self.mode, self.selected_aircraft.as_ref()) {
            (InteractionMode::PickPushback { with_startup, .. }, Some(aircraft_id)) => {
                Some((aircraft_id, *with_startup))
            }
            _ => None,
        }
    }

    #[must_use]
    pub(super) const fn has_pushback_target(&self) -> bool {
        self.pushback_target().is_some()
    }

    #[must_use]
    pub(super) const fn pushback_target_index(&self) -> Option<usize> {
        match self.pushback_target() {
            Some(target) => Some(target.index),
            None => None,
        }
    }

    #[must_use]
    const fn pushback_target(&self) -> Option<&PushbackTarget> {
        match &self.mode {
            InteractionMode::PickPushback {
                target: Some(target),
                ..
            } => Some(target),
            _ => None,
        }
    }

    pub(super) fn dismiss_pushback_target(&mut self) -> bool {
        let InteractionMode::PickPushback { target, .. } = &mut self.mode else {
            return false;
        };
        target.take().is_some()
    }

    pub(super) fn cancel_pushback(&mut self) -> bool {
        if !matches!(self.mode, InteractionMode::PickPushback { .. }) {
            return false;
        }
        self.mode = InteractionMode::Idle;
        true
    }

    #[must_use]
    pub(super) fn pick_pushback_target(
        &mut self,
        is_student: bool,
        index: usize,
        anchor: &Anchor,
    ) -> Option<TrainerCommand> {
        let (aircraft_id, with_startup) = self.pushback_selection(is_student)?;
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
    fn choose_pushback_heading(
        &mut self,
        is_student: bool,
        anchor: &Anchor,
        facing_deg: u16,
    ) -> Option<TrainerCommand> {
        self.pushback_target()?;
        let (aircraft_id, with_startup) = self.pushback_selection(is_student)?;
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
    let count = heading_count.max(1);
    let fitting_columns = ((f32::from(map.size.width - sides + HEADING_GAP).max(0.0)
        / f32::from(step)) as usize)
        .clamp(1, 4);
    let columns = fitting_columns.min(count);
    let rows = count.div_ceil(columns);
    let dimensions = size(
        (columns as f32 * step - HEADING_GAP + sides).min(map.size.width),
        ((HEADING_HEIGHT + HEADING_GAP) * rows as f32 - HEADING_GAP + HEADING_HEADER + sides)
            .min(map.size.height),
    );
    Bounds::new(popover_offset(center, map, dimensions), dimensions)
}

impl SectorViewer {
    #[must_use]
    fn pushback_anchor_at(&self, cursor: Point<Pixels>) -> Option<usize> {
        let is_student = self.student.is_some();
        let map = self.canvas_bounds.get();
        let anchors = visible_anchors(
            selected_airport(self.sector.as_ref(), self.selected),
            is_student,
        );
        self.airport_bounds.and_then(|bounds| {
            let transform = self.camera.layout(bounds, viewport(map));
            map_anchor_at(
                anchors,
                |position| project_map_point(transform, map.origin, position),
                cursor,
                map,
                AnchorFilter::PushbackOnly,
            )
        })
    }

    pub(super) fn dismiss_offscreen_pushback_target(&mut self) -> bool {
        let Some(target) = self.interaction.pushback_target_index() else {
            return false;
        };
        let is_student = self.student.is_some();
        let map = self.canvas_bounds.get();
        let visible = self
            .airport_bounds
            .zip(
                visible_anchors(
                    selected_airport(self.sector.as_ref(), self.selected),
                    is_student,
                )
                .get(target),
            )
            .is_some_and(|(bounds, anchor)| {
                let transform = self.camera.layout(bounds, viewport(map));
                let center = project_map_point(transform, map.origin, anchor.position);
                map.contains(&center)
            });
        if visible {
            return false;
        }
        self.interaction.dismiss_pushback_target()
    }

    pub(super) fn click_pushback_map(
        &mut self,
        cursor: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_student = self.student.is_some();
        if self.interaction.pushback_selection(is_student).is_none() {
            return false;
        }
        let picked = self.pushback_anchor_at(cursor);
        let anchors = visible_anchors(
            selected_airport(self.sector.as_ref(), self.selected),
            is_student,
        );
        if let Some((index, anchor)) =
            picked.and_then(|index| anchors.get(index).map(|anchor| (index, anchor)))
        {
            if let Some(command) = self
                .interaction
                .pick_pushback_target(is_student, index, anchor)
            {
                self.send_trainer_command(command, cx);
            }
        } else {
            self.interaction.cancel_pushback();
        }
        cx.notify();
        true
    }

    fn click_pushback_heading(&mut self, target: usize, heading: u16, cx: &mut Context<Self>) {
        if self
            .interaction
            .pushback_target()
            .is_none_or(|active| active.index != target)
        {
            return;
        }
        let is_student = self.student.is_some();
        let Some(anchor) = visible_anchors(
            selected_airport(self.sector.as_ref(), self.selected),
            is_student,
        )
        .get(target) else {
            return;
        };
        if let Some(command) = self
            .interaction
            .choose_pushback_heading(is_student, anchor, heading)
        {
            self.send_trainer_command(command, cx);
            cx.notify();
        }
    }

    pub(super) fn render_pushback_headings(
        &self,
        airport: Option<&Airport>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let is_student = self.student.is_some();
        self.interaction.pushback_selection(is_student)?;
        let target = self.interaction.pushback_target()?;
        let target_index = target.index;
        let anchor = visible_anchors(airport, is_student).get(target_index)?;
        let map = self.canvas_bounds.get();
        let transform = self.camera.layout(self.airport_bounds?, viewport(map));
        let center = project_map_point(transform, map.origin, anchor.position);
        let popover = heading_popover_bounds(center, map, target.headings.len())?;

        Some(
            div()
                .id("pushback-heading-picker")
                .absolute()
                .top(popover.origin.y)
                .left(popover.origin.x)
                .w(popover.size.width)
                .h(popover.size.height)
                .flex()
                .flex_col()
                .occlude()
                .overflow_hidden()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .on_mouse_down_out(cx.listener(|viewer, event: &MouseDownEvent, _, cx| {
                    let active_target = viewer.interaction.pushback_target_index();
                    if !viewer.canvas_bounds.get().contains(&event.position) {
                        if viewer.interaction.cancel_pushback() {
                            cx.notify();
                        }
                        return;
                    }
                    if event.button == MouseButton::Right {
                        // Let `open_aircraft_menu` cancel pushback and open the clicked menu.
                        return;
                    }
                    let switching_anchor = event.button == MouseButton::Left
                        && viewer
                            .pushback_anchor_at(event.position)
                            .is_some_and(|index| Some(index) != active_target);
                    if viewer.interaction.dismiss_pushback_target() {
                        if !switching_anchor {
                            cx.stop_propagation();
                        }
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .h(HEADING_HEADER)
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .px(HEADING_PADDING)
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(div().truncate().child(target.header.clone())),
                )
                .child(
                    div()
                        .id("pushback-heading-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .p(HEADING_PADDING)
                                .gap(HEADING_GAP)
                                .children(target.headings.iter().map(|(heading, label)| {
                                    let heading = *heading;
                                    div()
                                        .id(usize::from(heading))
                                        .w(HEADING_WIDTH)
                                        .h(HEADING_HEIGHT)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(rgb(BORDER))
                                        .text_color(rgb(ANCHOR_HOVERED))
                                        .text_sm()
                                        .cursor_pointer()
                                        .hover(|style| style.bg(rgb(SELECTED)))
                                        .child(label.clone())
                                        .on_click(cx.listener(move |viewer, _, _, cx| {
                                            viewer.click_pushback_heading(
                                                target_index,
                                                heading,
                                                cx,
                                            );
                                        }))
                                })),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        ids::AircraftId, protocol::TrainerCommand, AnchorCapability, AnchorSpeedClass,
    };
    use gpui::{point, px, size, Bounds};

    use super::{
        heading_layout, heading_popover_bounds, map_anchor_at, pushback_headings,
        supports_pushback, AnchorFilter, InstructorInteraction, InteractionMode,
    };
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

    fn assert_command(command: Option<TrainerCommand>, facing: u16, startup: bool) {
        assert!(
            matches!(
                &command,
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
        let project = |[x, y]: [f64; 2]| point(px(x as f32), px(y as f32));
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
                interaction.pick_pushback_target(false, 2, &anchor(&[90])),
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
        assert!(interaction
            .pick_pushback_target(false, 0, &anchor(&[]))
            .is_none());
        assert_eq!(interaction.mode, InteractionMode::pick_pushback(false));
        assert!(!interaction.has_pushback_target());
    }

    #[test]
    fn multiple_headings_wait_for_an_advertised_choice() {
        for startup in [false, true] {
            let mut interaction = picking(startup);
            let target = anchor(&[270, 90]);
            assert!(interaction
                .pick_pushback_target(false, 2, &target)
                .is_none());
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
            assert!(interaction
                .choose_pushback_heading(false, &target, 180)
                .is_none());
            assert_command(
                interaction.choose_pushback_heading(false, &target, 270),
                270,
                startup,
            );
            assert_eq!(interaction.mode, InteractionMode::Idle);
            assert!(!interaction.has_pushback_target());
        }
    }

    #[test]
    fn student_role_cannot_pick_or_dispatch_pushback() {
        let mut interaction = picking(true);
        let target = anchor(&[90, 270]);
        assert!(interaction.pushback_selection(true).is_none());
        assert!(interaction
            .pick_pushback_target(true, 2, &anchor(&[90]))
            .is_none());
        assert!(interaction.pick_pushback_target(true, 2, &target).is_none());
        assert!(!interaction.has_pushback_target());

        assert!(interaction
            .pick_pushback_target(false, 2, &target)
            .is_none());
        assert!(interaction
            .choose_pushback_heading(true, &target, 90)
            .is_none());
    }

    #[test]
    fn canceling_pushback_clears_mode_and_target_while_keeping_selection() {
        let mut interaction = picking(true);
        let target = anchor(&[90, 270]);
        assert!(interaction
            .pick_pushback_target(false, 2, &target)
            .is_none());
        assert!(interaction.cancel_pushback());
        assert_eq!(interaction.mode, InteractionMode::Idle);
        assert!(!interaction.has_pushback_target());
        assert!(interaction
            .choose_pushback_heading(false, &target, 90)
            .is_none());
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
        assert!(interaction.pick_pushback_target(false, 1, &first).is_none());
        assert_eq!(interaction.pushback_target_index(), Some(1));

        assert!(interaction.dismiss_pushback_target());
        assert_eq!(interaction.pushback_target_index(), None);
        assert_eq!(interaction.mode, InteractionMode::pick_pushback(true));
        assert!(!interaction.dismiss_pushback_target());

        let command = interaction.pick_pushback_target(false, 2, &second);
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
}
