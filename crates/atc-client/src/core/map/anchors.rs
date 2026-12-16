use crate::sector::{Airport, Anchor};
use atc_shared::{runway::RunwayDesignator, AnchorCapability, AnchorSpeedClass};
use gpui::{Bounds, Pixels, Point};
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AnchorFilter {
    All,
    PushbackOnly,
    TaxiOnly,
    TdzOnly,
}

impl AnchorFilter {
    #[must_use]
    pub(crate) fn matches(self, anchor: &Anchor) -> bool {
        match self {
            Self::All => true,
            Self::PushbackOnly => supports_pushback(anchor),
            Self::TaxiOnly => supports_taxi(anchor),
            Self::TdzOnly => supports_runway_landing(anchor),
        }
    }
}

pub(crate) fn pushback_headings(anchor: &Anchor) -> impl Iterator<Item = u16> + '_ {
    anchor
        .ground
        .capabilities
        .iter()
        .filter_map(|capability| match *capability {
            AnchorCapability::PushbackFacing(heading) => Some(heading),
            AnchorCapability::Taxi | AnchorCapability::Tora | AnchorCapability::Tdz => None,
        })
}

#[must_use]
pub(crate) fn supports_pushback(anchor: &Anchor) -> bool {
    pushback_headings(anchor).next().is_some()
}

#[must_use]
pub(crate) fn supports_taxi(anchor: &Anchor) -> bool {
    anchor.ground.capabilities.contains(&AnchorCapability::Taxi)
}

#[must_use]
pub(crate) fn supports_tora(anchor: &Anchor) -> bool {
    anchor.ground.capabilities.contains(&AnchorCapability::Tora)
}

#[must_use]
pub(crate) fn supports_tdz(anchor: &Anchor) -> bool {
    anchor.ground.capabilities.contains(&AnchorCapability::Tdz)
}

/// Runway designator, such as `36R`, parsed from an anchor ID like `RWY-36R-TORA` or `RWY-36R-TDZ`.
#[must_use]
pub fn runway_designator(anchor_id: &str) -> Option<String> {
    RunwayDesignator::from_anchor_id(anchor_id).map(|designator| designator.to_string())
}

#[cfg(test)]
#[must_use]
pub(crate) fn supports_runway_takeoff(anchor: &Anchor) -> bool {
    supports_tora(anchor) && RunwayDesignator::from_anchor_id(anchor.id()).is_some()
}

#[must_use]
pub(crate) fn supports_runway_landing(anchor: &Anchor) -> bool {
    supports_tdz(anchor) && RunwayDesignator::from_anchor_id(anchor.id()).is_some()
}

#[must_use]
pub(crate) fn map_anchor_at(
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
            .filter(|(_, anchor)| filter.matches(anchor))
            .map(|(index, anchor)| (index, project(anchor.position))),
        cursor,
        bounds,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnchorPaintMode {
    Normal,
    PickingPushback { selected_target: Option<usize> },
    PickingRoute,
    PickingLanding,
}

impl AnchorPaintMode {
    /// Capability filter identifying emphasized anchors in this paint mode.
    #[must_use]
    pub(crate) const fn filter(self) -> AnchorFilter {
        match self {
            Self::Normal => AnchorFilter::All,
            Self::PickingPushback { .. } => AnchorFilter::PushbackOnly,
            Self::PickingRoute => AnchorFilter::TaxiOnly,
            Self::PickingLanding => AnchorFilter::TdzOnly,
        }
    }

    /// Hover hit-test filter for this mode, suppressing hover while the pushback popover is open.
    #[must_use]
    pub(crate) const fn hover_filter(self) -> Option<AnchorFilter> {
        match self {
            Self::PickingPushback {
                selected_target: Some(_),
            } => None,
            _ => Some(self.filter()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnchorMarkerShape {
    Circle,
    Diamond,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnchorTone {
    Standard,
    Main,
    Tora,
    Tdz,
    Hovered,
    Dimmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnchorStroke {
    Map,
    Highlight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AnchorVisual {
    pub(crate) tone: AnchorTone,
    pub(crate) shape: AnchorMarkerShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AnchorMarkerStyle {
    pub(crate) shape: AnchorMarkerShape,
    pub(crate) tone: AnchorTone,
    pub(crate) stroke: AnchorStroke,
    pub(crate) enlarged: bool,
}

#[must_use]
pub(crate) fn anchor_marker_style(
    anchor: &Anchor,
    mode: AnchorPaintMode,
    emphasized: bool,
) -> AnchorMarkerStyle {
    let visual = classify_anchor_visual(anchor);
    let (tone, stroke, enlarged) = match mode {
        AnchorPaintMode::Normal => {
            if emphasized {
                (AnchorTone::Hovered, AnchorStroke::Map, true)
            } else {
                (visual.tone, AnchorStroke::Map, false)
            }
        }
        AnchorPaintMode::PickingPushback { .. } => {
            if supports_pushback(anchor) {
                if emphasized {
                    (AnchorTone::Hovered, AnchorStroke::Highlight, true)
                } else {
                    (AnchorTone::Hovered, AnchorStroke::Map, false)
                }
            } else {
                (AnchorTone::Dimmed, AnchorStroke::Map, false)
            }
        }
        AnchorPaintMode::PickingRoute => {
            if supports_taxi(anchor) {
                if emphasized {
                    (AnchorTone::Hovered, AnchorStroke::Highlight, true)
                } else {
                    (visual.tone, AnchorStroke::Highlight, false)
                }
            } else {
                (AnchorTone::Dimmed, AnchorStroke::Map, false)
            }
        }
        AnchorPaintMode::PickingLanding => {
            if supports_runway_landing(anchor) {
                if emphasized {
                    (AnchorTone::Hovered, AnchorStroke::Highlight, true)
                } else {
                    (AnchorTone::Tdz, AnchorStroke::Highlight, false)
                }
            } else {
                (AnchorTone::Dimmed, AnchorStroke::Map, false)
            }
        }
    };
    AnchorMarkerStyle {
        shape: visual.shape,
        tone,
        stroke,
        enlarged,
    }
}

pub(crate) fn visible_anchors<'a>(
    airport: Option<&'a Airport>,
    role: &crate::core::role::ClientRole,
) -> &'a [Anchor] {
    if role.instructor().is_some() {
        airport_anchors(airport)
    } else {
        &[]
    }
}

pub(crate) fn airport_anchors(airport: Option<&Airport>) -> &[Anchor] {
    airport
        .and_then(|airport| airport.anchors.as_deref().ok())
        .unwrap_or_default()
}

#[must_use]
pub(crate) fn classify_anchor_visual(anchor: &Anchor) -> AnchorVisual {
    let has_pushback = supports_pushback(anchor);
    let has_tora = supports_tora(anchor);
    let has_tdz = supports_tdz(anchor);
    let tone = if has_tora {
        AnchorTone::Tora
    } else if has_tdz {
        AnchorTone::Tdz
    } else {
        match anchor.ground.speed_class {
            AnchorSpeedClass::Standard => AnchorTone::Standard,
            AnchorSpeedClass::Main => AnchorTone::Main,
        }
    };
    let shape = if has_pushback {
        AnchorMarkerShape::Diamond
    } else if has_tora || has_tdz {
        AnchorMarkerShape::Square
    } else {
        AnchorMarkerShape::Circle
    };
    AnchorVisual { tone, shape }
}

#[must_use]
pub(crate) fn anchor_tooltip(anchor: &Anchor) -> String {
    let mut headings = Vec::with_capacity(anchor.ground.capabilities.len());
    headings.extend(pushback_headings(anchor));
    headings.sort_unstable();
    let has_tora = supports_tora(anchor);
    let has_tdz = supports_tdz(anchor);

    let extra_len = if has_tora { " · TORA".len() } else { 0 }
        + if has_tdz { " · TDZ".len() } else { 0 }
        + if headings.is_empty() {
            0
        } else {
            " · ".len() + headings.len() * ("000°".len() + " / ".len())
        }
        + if anchor.ground.speed_class == AnchorSpeedClass::Main {
            " · 30 kt".len()
        } else {
            0
        };
    let id = anchor.id();
    let mut text = String::with_capacity(id.len() + extra_len);
    text.push_str(id);
    if has_tora {
        text.push_str(" · TORA");
    }
    if has_tdz {
        text.push_str(" · TDZ");
    }
    if !headings.is_empty() {
        text.push_str(" · ");
        for (index, heading) in headings.iter().enumerate() {
            if index > 0 {
                text.push_str(" / ");
            }
            let _ = write!(text, "{heading:03}°");
        }
    }
    if anchor.ground.speed_class == AnchorSpeedClass::Main {
        text.push_str(" · 30 kt");
    }
    text
}

pub(crate) fn hovered_anchor(
    centers: impl Iterator<Item = (usize, Point<Pixels>)>,
    cursor: Point<Pixels>,
    bounds: Bounds<Pixels>,
) -> Option<usize> {
    if !bounds.contains(&cursor) {
        return None;
    }
    centers
        .filter(|(_, center)| bounds.contains(center))
        .filter_map(|(index, center)| {
            let delta = center - cursor;
            let distance = f64::from(delta.x).powi(2) + f64::from(delta.y).powi(2);
            (distance <= 9.0_f64.powi(2)).then_some((index, distance))
        })
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        view_model::{ScreenViewModel, WorkspaceViewModel},
        workspace::{RuntimeEvent, UserIntent, WorkspaceConfig, WorkspaceState},
    };
    use crate::{
        core::{
            map::traffic,
            role::{ClientRole, StudentRoleState},
        },
        sector,
    };
    use atc_shared::scenario::ScenarioFile;
    use atc_shared::{
        ids::{PositionId, SessionId, StudentToken},
        protocol::JoinStudentResponse,
        role::StudentPositionType,
    };
    use gpui::{point, px, size};
    #[test]
    fn hover_picks_the_closest_visible_anchor_and_clears_off_target() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let centers = [
            point(px(20.), px(20.)),
            point(px(27.), px(20.)),
            point(px(-1.), px(40.)),
        ];
        let hit = |x, y| hovered_anchor(centers.into_iter().enumerate(), point(px(x), px(y)), map);
        assert_eq!(hit(26., 20.), Some(1));
        assert_eq!(hit(20., 20.), Some(0));
        assert_eq!(hit(60., 60.), None);
        assert_eq!(hit(1., 40.), None);
    }

    #[test]
    fn classifies_anchor_markers_by_speed_class_and_pushback_capability() {
        let anchor = |id: &str, speed_class, capabilities| Anchor {
            ground: atc_shared::GroundAnchor {
                id: id.into(),
                lat_deg: 50.33,
                lon_deg: 30.89,
                speed_class,
                capabilities,
            },
            position: [0.0, 0.0],
        };

        assert_eq!(
            classify_anchor_visual(&anchor(
                "STAND-101",
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            )),
            AnchorVisual {
                shape: AnchorMarkerShape::Circle,
                tone: AnchorTone::Standard,
            }
        );
        assert_eq!(
            classify_anchor_visual(&anchor(
                "TWY-B1",
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            )),
            AnchorVisual {
                shape: AnchorMarkerShape::Circle,
                tone: AnchorTone::Main,
            }
        );
        assert_eq!(
            classify_anchor_visual(&anchor(
                "PB-101",
                AnchorSpeedClass::Standard,
                vec![
                    AnchorCapability::Taxi,
                    AnchorCapability::PushbackFacing(90),
                    AnchorCapability::PushbackFacing(270),
                ],
            )),
            AnchorVisual {
                shape: AnchorMarkerShape::Diamond,
                tone: AnchorTone::Standard,
            }
        );
        assert_eq!(
            classify_anchor_visual(&anchor(
                "PB-MAIN",
                AnchorSpeedClass::Main,
                vec![AnchorCapability::PushbackFacing(180)],
            )),
            AnchorVisual {
                shape: AnchorMarkerShape::Diamond,
                tone: AnchorTone::Main,
            }
        );
    }

    #[test]
    fn formats_anchor_tooltips_with_sorted_pushback_headings_and_main_speed() {
        let anchor = |id: &str, speed_class, capabilities| Anchor {
            ground: atc_shared::GroundAnchor {
                id: id.into(),
                lat_deg: 50.33,
                lon_deg: 30.89,
                speed_class,
                capabilities,
            },
            position: [0.0, 0.0],
        };

        assert_eq!(
            anchor_tooltip(&anchor(
                "STAND-101",
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            )),
            "STAND-101"
        );
        assert_eq!(
            anchor_tooltip(&anchor(
                "TWY-B1",
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            )),
            "TWY-B1 · 30 kt"
        );
        assert_eq!(
            anchor_tooltip(&anchor(
                "PB-101",
                AnchorSpeedClass::Standard,
                vec![
                    AnchorCapability::Taxi,
                    AnchorCapability::PushbackFacing(270),
                    AnchorCapability::PushbackFacing(90),
                ],
            )),
            "PB-101 · 090° / 270°"
        );
        assert_eq!(
            anchor_tooltip(&anchor(
                "PB-000",
                AnchorSpeedClass::Main,
                vec![AnchorCapability::PushbackFacing(0)],
            )),
            "PB-000 · 000° · 30 kt"
        );
    }

    #[test]
    fn student_view_hides_all_ground_anchors_while_rendering_real_scale_silhouettes() {
        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("UKBU.isc");
        let include = directory.path().join("Include");
        let anchors_dir = directory.path().join("anchors");
        std::fs::create_dir(&include).unwrap();
        std::fs::create_dir(&anchors_dir).unwrap();
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.33;30.88;50.34;30.89;RUNWAY;\n",
        )
        .unwrap();
        std::fs::write(include.join("ukbb.gts"), "100;UKBB;50.335;30.887;\n").unwrap();
        std::fs::write(
            anchors_dir.join("UKBB.toml"),
            concat!(
                "[[anchors]]\nid = 'PB-100'\nlat = 50.335\nlon = 30.887\n",
                "speed_class = 'main'\ncapabilities = ['TAXI', 'PUSHBACK_FACING_090']\n",
            ),
        )
        .unwrap();

        let sector = sector::load(&manifest).unwrap();
        let airport = &sector.airports[0];
        assert_eq!(
            visible_anchors(Some(airport), &ClientRole::Instructor(Box::default())).len(),
            1
        );
        assert!(visible_anchors(
            Some(airport),
            &ClientRole::Student(StudentRoleState::JoinForm { suspended: None })
        )
        .is_empty());

        let mut scenario = ScenarioFile::from_toml_str(include_str!(
            "../../../../../docs/scenarios/ukbb-ground-sample.toml"
        ))
        .unwrap();
        scenario.aircraft.truncate(1);
        let (_, resolved) = sector.resolve_scenario(&scenario).unwrap();
        let item = traffic::build_render_items(
            Some("UKBB"),
            airport,
            &resolved.aircraft,
            crate::core::visibility::AircraftVisibilityPolicy::surface(),
            atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        )
        .next()
        .expect("student session still produces aircraft render items");
        assert_eq!(item.aircraft_model(), atc_shared::AircraftModel::B737);

        let admission = JoinStudentResponse {
            student_token: StudentToken::new("student"),
            session_id: SessionId::new("session"),
            position_id: PositionId::new("ground"),
            position_type: StudentPositionType::Gnd,
            sector_id: sector.identity.sector_id.clone(),
            sector_name: sector.identity.name.clone(),
            airport_icao: Some("UKBB".into()),
        };
        // Corrupt the local anchor catalog; anchor files sit outside the sector hash, so
        // the student still matches while the instructor would surface the anchor error.
        std::fs::write(anchors_dir.join("UKBB.toml"), "invalid").unwrap();
        let broken_anchors_sector = sector::load(&manifest).unwrap();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(UserIntent::ShowJoinForm);
        workspace.apply(UserIntent::SubmitJoin {
            address_result: Ok("http://localhost".into()),
            raw_invitation: "join-123".into(),
        });
        workspace.apply(RuntimeEvent::JoinCompleted {
            address: "http://localhost".into(),
            result: Ok(Box::new(admission)),
        });
        workspace.apply(RuntimeEvent::StartSectorLoad(manifest));
        workspace.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(broken_anchors_sector)),
        });
        let view = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(props) = view.screen else {
            panic!("an admitted student with a matching sector can view the map");
        };
        assert!(view.error.is_none());
        assert!(!props.chrome.allow_aircraft_menu);
        assert!(
            props.anchor_paint.is_none()
                && props.menu.is_none()
                && props.pushback.is_none()
                && props.selected_route.is_none()
                && props.control_panel.is_none()
        );
        assert!(props.toolbar.host.is_none() && props.scenario.is_none());
        assert!(props.student.is_some());
        assert!(props.status.unwrap().prompt.is_none());
    }

    #[test]
    fn pushback_picking_dims_taxi_anchors_and_distinguishes_hovered_pushback_targets() {
        let taxi = Anchor {
            ground: atc_shared::GroundAnchor {
                id: "TWY-B1".into(),
                lat_deg: 0.0,
                lon_deg: 0.0,
                speed_class: AnchorSpeedClass::Main,
                capabilities: vec![AnchorCapability::Taxi],
            },
            position: [0.0; 2],
        };
        let pushback = Anchor {
            ground: atc_shared::GroundAnchor {
                id: "PB-101".into(),
                lat_deg: 0.0,
                lon_deg: 0.0,
                speed_class: AnchorSpeedClass::Standard,
                capabilities: vec![
                    AnchorCapability::Taxi,
                    AnchorCapability::PushbackFacing(90),
                    AnchorCapability::PushbackFacing(270),
                ],
            },
            position: [0.0; 2],
        };

        let picking = AnchorPaintMode::PickingPushback {
            selected_target: None,
        };
        let dimmed = anchor_marker_style(&taxi, picking, false);
        assert_eq!(dimmed.tone, AnchorTone::Dimmed);
        assert!(!dimmed.enlarged);

        let highlighted = anchor_marker_style(&pushback, picking, false);
        let emphasized = anchor_marker_style(&pushback, picking, true);
        assert_eq!(highlighted.tone, AnchorTone::Hovered);
        assert!(!highlighted.enlarged);
        assert_eq!(emphasized.tone, AnchorTone::Hovered);
        assert!(emphasized.enlarged);
        assert_ne!(highlighted, emphasized);

        let normal = anchor_marker_style(&pushback, AnchorPaintMode::Normal, false);
        assert_eq!(normal.tone, AnchorTone::Standard);
        assert!(!normal.enlarged);
    }

    #[test]
    fn route_picking_dims_non_taxi_anchors_and_highlights_taxi_anchors() {
        let taxi_main = Anchor {
            ground: atc_shared::GroundAnchor {
                id: "TWY-B1".into(),
                lat_deg: 0.0,
                lon_deg: 0.0,
                speed_class: AnchorSpeedClass::Main,
                capabilities: vec![AnchorCapability::Taxi],
            },
            position: [26.0, 20.0],
        };
        let pushback_only = Anchor {
            ground: atc_shared::GroundAnchor {
                id: "PB-ONLY".into(),
                lat_deg: 0.0,
                lon_deg: 0.0,
                speed_class: AnchorSpeedClass::Standard,
                capabilities: vec![AnchorCapability::PushbackFacing(90)],
            },
            position: [20.0, 20.0],
        };

        let dimmed = anchor_marker_style(&pushback_only, AnchorPaintMode::PickingRoute, false);
        assert_eq!(dimmed.tone, AnchorTone::Dimmed);
        assert!(!dimmed.enlarged);

        let taxi_idle = anchor_marker_style(&taxi_main, AnchorPaintMode::PickingRoute, false);
        assert_eq!(taxi_idle.tone, AnchorTone::Main);
        assert_eq!(taxi_idle.stroke, AnchorStroke::Highlight);
        assert!(!taxi_idle.enlarged);

        let taxi_hovered = anchor_marker_style(&taxi_main, AnchorPaintMode::PickingRoute, true);
        assert_eq!(taxi_hovered.tone, AnchorTone::Hovered);
        assert_eq!(taxi_hovered.stroke, AnchorStroke::Highlight);
        assert!(taxi_hovered.enlarged);

        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(100.0), px(100.0)));
        let anchors = [pushback_only, taxi_main];
        let project = |pos| crate::core::map::camera::pixel_point(gpui::Point::default(), pos);
        let cursor = point(px(20.0), px(20.0));
        assert_eq!(
            map_anchor_at(&anchors, project, cursor, map, AnchorFilter::All),
            Some(0)
        );
        assert_eq!(
            map_anchor_at(&anchors, project, cursor, map, AnchorFilter::TaxiOnly),
            Some(1)
        );
    }

    #[test]
    fn runway_tdz_and_tora_capabilities_respect_taxi_and_pushback_filters() {
        let tdz_only = Anchor {
            ground: atc_shared::GroundAnchor {
                id: "RWY-36R-TDZ".into(),
                lat_deg: 0.0,
                lon_deg: 0.0,
                speed_class: AnchorSpeedClass::Main,
                capabilities: vec![AnchorCapability::Tdz],
            },
            position: [20.0, 20.0],
        };
        let tora_taxi = Anchor {
            ground: atc_shared::GroundAnchor {
                id: "RWY-36R-TORA".into(),
                lat_deg: 0.0,
                lon_deg: 0.0,
                speed_class: AnchorSpeedClass::Main,
                capabilities: vec![AnchorCapability::Taxi, AnchorCapability::Tora],
            },
            position: [26.0, 20.0],
        };
        assert!(!supports_taxi(&tdz_only));
        assert!(!supports_pushback(&tdz_only));
        assert!(supports_taxi(&tora_taxi));
        assert!(!supports_pushback(&tora_taxi));

        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(100.0), px(100.0)));
        let anchors = [tdz_only, tora_taxi];
        let project = |pos| crate::core::map::camera::pixel_point(gpui::Point::default(), pos);
        let cursor = point(px(20.0), px(20.0));
        assert_eq!(
            map_anchor_at(&anchors, project, cursor, map, AnchorFilter::All),
            Some(0)
        );
        assert_eq!(
            map_anchor_at(&anchors, project, cursor, map, AnchorFilter::TaxiOnly),
            Some(1)
        );
        assert_eq!(
            map_anchor_at(&anchors, project, cursor, map, AnchorFilter::PushbackOnly),
            None
        );
        assert_eq!(
            map_anchor_at(&anchors, project, cursor, map, AnchorFilter::TdzOnly),
            Some(0)
        );

        let pushback_anchors = [
            Anchor {
                ground: atc_shared::GroundAnchor {
                    id: "TAXI-ONLY".into(),
                    lat_deg: 0.0,
                    lon_deg: 0.0,
                    speed_class: AnchorSpeedClass::Standard,
                    capabilities: vec![AnchorCapability::Taxi],
                },
                position: [20.0, 20.0],
            },
            Anchor {
                ground: atc_shared::GroundAnchor {
                    id: "PB-90".into(),
                    lat_deg: 0.0,
                    lon_deg: 0.0,
                    speed_class: AnchorSpeedClass::Standard,
                    capabilities: vec![
                        AnchorCapability::Taxi,
                        AnchorCapability::PushbackFacing(90),
                    ],
                },
                position: [26.0, 20.0],
            },
        ];
        assert_eq!(
            map_anchor_at(
                &pushback_anchors,
                project,
                cursor,
                map,
                AnchorFilter::PushbackOnly,
            ),
            Some(1)
        );
    }

    #[test]
    fn tora_and_tdz_anchors_project_distinct_cues_tooltips_and_landing_pick_highlights() {
        let anchor = |id: &str, capabilities| Anchor {
            ground: atc_shared::GroundAnchor {
                id: id.into(),
                lat_deg: 50.33,
                lon_deg: 30.90,
                speed_class: AnchorSpeedClass::Main,
                capabilities,
            },
            position: [20.0, 20.0],
        };
        let tora = anchor(
            "RWY-36R-TORA",
            vec![AnchorCapability::Taxi, AnchorCapability::Tora],
        );
        let tdz = anchor("RWY-36R-TDZ", vec![AnchorCapability::Tdz]);
        let invalid_tdz = anchor("APRON-TDZ", vec![AnchorCapability::Tdz]);
        let taxi = anchor("TWY-B1", vec![AnchorCapability::Taxi]);

        assert_eq!(runway_designator("RWY-36R-TORA").as_deref(), Some("36R"));
        assert_eq!(runway_designator("rwy-07-tdz").as_deref(), Some("07"));
        assert_eq!(runway_designator("APRON-TDZ"), None);
        assert_eq!(runway_designator("RWY-37-TDZ"), None);

        assert!(supports_runway_takeoff(&tora));
        assert!(!supports_runway_landing(&tora));
        assert!(supports_runway_landing(&tdz));
        assert!(!supports_runway_landing(&invalid_tdz));

        assert_eq!(
            classify_anchor_visual(&tora),
            AnchorVisual {
                tone: AnchorTone::Tora,
                shape: AnchorMarkerShape::Square,
            }
        );
        assert_eq!(
            classify_anchor_visual(&tdz),
            AnchorVisual {
                tone: AnchorTone::Tdz,
                shape: AnchorMarkerShape::Square,
            }
        );
        assert_eq!(anchor_tooltip(&tora), "RWY-36R-TORA · TORA · 30 kt");
        assert_eq!(anchor_tooltip(&tdz), "RWY-36R-TDZ · TDZ · 30 kt");

        // PickingLanding highlights only valid TDZ anchors and dims TORA/taxi/unnamed TDZ anchors.
        let tdz_idle = anchor_marker_style(&tdz, AnchorPaintMode::PickingLanding, false);
        assert_eq!(tdz_idle.tone, AnchorTone::Tdz);
        assert_eq!(tdz_idle.stroke, AnchorStroke::Highlight);
        assert!(!tdz_idle.enlarged);

        let tdz_hover = anchor_marker_style(&tdz, AnchorPaintMode::PickingLanding, true);
        assert_eq!(tdz_hover.tone, AnchorTone::Hovered);
        assert_eq!(tdz_hover.stroke, AnchorStroke::Highlight);
        assert!(tdz_hover.enlarged);

        for dimmed in [&tora, &taxi, &invalid_tdz] {
            let style = anchor_marker_style(dimmed, AnchorPaintMode::PickingLanding, false);
            assert_eq!(style.tone, AnchorTone::Dimmed);
            assert!(!style.enlarged);
        }
    }
}
