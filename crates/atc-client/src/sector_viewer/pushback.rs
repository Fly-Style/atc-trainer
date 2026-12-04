use atc_shared::{ids::AircraftId, protocol::TrainerCommand, AnchorCapability, GroundAnchorId};
use gpui::{div, prelude::*, px, rgb, size, Bounds, Context, Pixels, Point};

use super::{
    context_menu::menu_offset, hovered_anchor, project_map_point, viewport, visible_anchors,
    Airport, Anchor, InstructorInteraction, InteractionMode, SectorViewer, ANCHOR_HOVERED, BORDER,
    MUTED, PANEL, SELECTED,
};

const HEADING_WIDTH: Pixels = px(52.0);
const HEADING_HEIGHT: Pixels = px(28.0);
const HEADING_GAP: Pixels = px(4.0);
const HEADING_HEADER: Pixels = px(25.0);
const HEADING_PADDING: Pixels = px(6.0);

pub(super) fn pushback_headings(anchor: &Anchor) -> impl Iterator<Item = u16> + '_ {
    anchor
        .capabilities
        .iter()
        .filter_map(|capability| match *capability {
            AnchorCapability::PushbackFacing(heading) => Some(heading),
            AnchorCapability::Taxi => None,
        })
}

pub(super) fn map_anchor_at(
    anchors: &[Anchor],
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    cursor: Point<Pixels>,
    bounds: Bounds<Pixels>,
    pushback_only: bool,
) -> Option<usize> {
    hovered_anchor(
        anchors
            .iter()
            .enumerate()
            .filter(|(_, anchor)| !pushback_only || pushback_headings(anchor).next().is_some())
            .map(|(index, anchor)| (index, project(anchor.position))),
        cursor,
        bounds,
    )
}

impl InstructorInteraction {
    pub(super) fn pushback_selection(&self, is_student: bool) -> Option<(&AircraftId, bool)> {
        match self.mode {
            InteractionMode::PickPushback { with_startup } if !is_student => {
                Some((self.selected_aircraft.as_ref()?, with_startup))
            }
            _ => None,
        }
    }

    pub(super) fn cancel_pushback(&mut self) -> bool {
        if !matches!(self.mode, InteractionMode::PickPushback { .. }) {
            return false;
        }
        self.mode = InteractionMode::Idle;
        self.pushback_target = None;
        true
    }

    fn pick_pushback_target(
        &mut self,
        is_student: bool,
        index: usize,
        anchor: &Anchor,
    ) -> Option<TrainerCommand> {
        let (aircraft_id, with_startup) = self.pushback_selection(is_student)?;
        let mut headings = pushback_headings(anchor);
        let facing_deg = headings.next()?;
        if headings.next().is_some() {
            self.pushback_target = Some(index);
            return None;
        }
        let command = start_pushback(aircraft_id, anchor, facing_deg, with_startup);
        self.cancel_pushback();
        Some(command)
    }

    fn choose_pushback_heading(
        &mut self,
        is_student: bool,
        anchor: &Anchor,
        facing_deg: u16,
    ) -> Option<TrainerCommand> {
        self.pushback_target?;
        let (aircraft_id, with_startup) = self.pushback_selection(is_student)?;
        if !pushback_headings(anchor).any(|heading| heading == facing_deg) {
            return None;
        }
        let command = start_pushback(aircraft_id, anchor, facing_deg, with_startup);
        self.cancel_pushback();
        Some(command)
    }
}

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

fn heading_layout(
    center: Point<Pixels>,
    map: Bounds<Pixels>,
    heading_count: usize,
) -> Bounds<Pixels> {
    let borders = px(2.0);
    let sides = HEADING_PADDING * 2.0 + borders;
    let step = HEADING_WIDTH + HEADING_GAP;
    let fitting_columns =
        ((f32::from(map.size.width - sides + HEADING_GAP) / f32::from(step)) as usize).clamp(1, 4);
    let columns = fitting_columns.min(heading_count.max(1));
    let rows = heading_count.div_ceil(columns);
    let dimensions = size(
        (columns as f32 * step - HEADING_GAP + sides).min(map.size.width),
        ((HEADING_HEIGHT + HEADING_GAP) * rows as f32 - HEADING_GAP + HEADING_HEADER + sides)
            .min(map.size.height),
    );
    Bounds::new(menu_offset(center, map, dimensions), dimensions)
}

impl SectorViewer {
    pub(super) fn click_pushback_map(
        &mut self,
        cursor: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_student = self.student.is_some();
        if self.interaction.pushback_selection(is_student).is_none() {
            return false;
        }
        let map = self.canvas_bounds.get();
        let airport = self
            .sector
            .as_ref()
            .and_then(|(_, sector)| sector.airports.get(self.selected));
        let anchors = visible_anchors(airport, is_student);
        let picked = self.airport_bounds.and_then(|bounds| {
            let transform = self.camera.layout(bounds, viewport(map));
            map_anchor_at(
                anchors,
                |position| project_map_point(transform, map.origin, position),
                cursor,
                map,
                true,
            )
        });
        if let Some(index) = picked {
            if let Some(command) =
                self.interaction
                    .pick_pushback_target(is_student, index, &anchors[index])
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
        if self.interaction.pushback_target != Some(target) {
            return;
        }
        let is_student = self.student.is_some();
        let airport = self
            .sector
            .as_ref()
            .and_then(|(_, sector)| sector.airports.get(self.selected));
        let Some(anchor) = visible_anchors(airport, is_student).get(target) else {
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
        let target = self.interaction.pushback_target?;
        let anchor = visible_anchors(airport, is_student).get(target)?;
        let map = self.canvas_bounds.get();
        let transform = self.camera.layout(self.airport_bounds?, viewport(map));
        let center = project_map_point(transform, map.origin, anchor.position);
        let mut headings: Vec<_> = pushback_headings(anchor).collect();
        headings.sort_unstable();
        let popover = heading_layout(center, map, headings.len());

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
                .on_mouse_down_out(cx.listener(|viewer, event: &gpui::MouseDownEvent, _, cx| {
                    if viewer.interaction.cancel_pushback() {
                        if viewer.canvas_bounds.get().contains(&event.position) {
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
                        .child(div().truncate().child(format!("{} · Heading", anchor.id))),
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
                                .children(headings.into_iter().map(|heading| {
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
                                        .child(format!("{heading:03}°"))
                                        .on_click(cx.listener(move |viewer, _, _, cx| {
                                            viewer.click_pushback_heading(target, heading, cx);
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
        heading_layout, map_anchor_at, pushback_headings, InstructorInteraction, InteractionMode,
    };
    use crate::aurora::Anchor;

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
            mode: InteractionMode::PickPushback { with_startup },
            ..Default::default()
        }
    }

    fn assert_command(command: Option<TrainerCommand>, facing: u16, startup: bool) {
        assert!(matches!(
            command,
            Some(TrainerCommand::StartPushback {
                aircraft_id, anchor_id, facing_deg, with_startup,
            }) if aircraft_id.as_str() == "ac_001" && anchor_id.as_str() == "PB-101"
                && facing_deg == facing && with_startup == startup
        ));
    }

    #[test]
    fn only_pushback_capabilities_supply_headings() {
        assert_eq!(pushback_headings(&anchor(&[])).next(), None);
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
            map_anchor_at(&anchors, project, cursor, map, false),
            Some(0)
        );
        assert_eq!(map_anchor_at(&anchors, project, cursor, map, true), Some(1));
        assert_eq!(
            map_anchor_at(&anchors[..1], project, cursor, map, true),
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
            assert_eq!(interaction.pushback_target, None);
        }
    }

    #[test]
    fn multiple_headings_wait_for_an_advertised_choice() {
        for startup in [false, true] {
            let mut interaction = picking(startup);
            let target = anchor(&[270, 90]);
            assert!(interaction
                .pick_pushback_target(false, 2, &target)
                .is_none());
            assert_eq!(interaction.pushback_target, Some(2));
            assert!(interaction
                .choose_pushback_heading(false, &target, 180)
                .is_none());
            assert_command(
                interaction.choose_pushback_heading(false, &target, 270),
                270,
                startup,
            );
            assert_eq!(interaction.mode, InteractionMode::Idle);
            assert_eq!(interaction.pushback_target, None);
        }
    }

    #[test]
    fn outside_click_cancel_and_student_role_cannot_dispatch() {
        let mut interaction = picking(true);
        let target = anchor(&[90, 270]);
        assert!(interaction.pushback_selection(true).is_none());
        assert!(interaction
            .pick_pushback_target(true, 2, &anchor(&[90]))
            .is_none());
        assert!(interaction.pick_pushback_target(true, 2, &target).is_none());
        assert_eq!(interaction.pushback_target, None);
        assert!(interaction
            .pick_pushback_target(false, 2, &target)
            .is_none());
        assert!(interaction
            .choose_pushback_heading(true, &target, 90)
            .is_none());
        assert!(interaction.cancel_pushback());
        assert!(interaction
            .choose_pushback_heading(false, &target, 90)
            .is_none());
        assert_eq!(
            interaction.selected_aircraft,
            Some(AircraftId::new("ac_001"))
        );
    }

    #[test]
    fn heading_picker_stays_inside_all_edges_and_short_viewports() {
        for map in [
            Bounds::new(point(px(130.), px(64.)), size(px(500.), px(300.))),
            Bounds::new(point(px(130.), px(64.)), size(px(90.), px(64.))),
        ] {
            for cursor in [
                map.origin,
                map.top_right(),
                map.bottom_left(),
                map.bottom_right(),
            ] {
                let popup = heading_layout(cursor, map, 12);
                assert!(popup.left() >= px(0.) && popup.top() >= px(0.));
                assert!(popup.right() <= map.size.width);
                assert!(popup.bottom() <= map.size.height);
            }
        }
    }
}
