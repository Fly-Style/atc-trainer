//! Pure pointer and modifier arbitration for the map canvas.
//!
//! Translates raw shell facts (button, cursor position, hit-tested aircraft, map bounds,
//! `Ctrl` modifier) plus current [`WorkspaceState`] interaction mode into deterministic
//! pointer outcomes and core intents.

use atc_shared::ids::{AircraftId, GroundAnchorId};
use gpui::{Bounds, Pixels, Point};

use super::{
    instructor::pushback::OutsideClickButton,
    map::anchors::{airport_anchors, AnchorFilter},
    role::InteractionMode,
    workspace::{PushbackIntent, RouteIntent, UserIntent, VectorIntent, WorkspaceState},
};

/// Mouse button relevant to map canvas pointer arbitration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapButton {
    Left,
    Right,
    Other,
}

/// Raw facts captured by the shell on a map mouse-down event.
#[derive(Debug, Clone, PartialEq)]
pub struct MapPress {
    pub button: MapButton,
    pub position: Point<Pixels>,
    pub map_bounds: Bounds<Pixels>,
    pub hit_aircraft: Option<AircraftId>,
    pub hit_label: bool,
    pub control: bool,
}

/// Outcome of a map mouse-down event decided from [`MapPress`] and core interaction mode.
#[derive(Debug, Clone, PartialEq)]
pub enum PressOutcome {
    /// Commit a heading vector at `position` (entering Ctrl-hold vectoring first if needed).
    CommitVector { enter_ctrl_hold: bool },
    /// Open (or dismiss/cancel) the aircraft context menu at `anchor`.
    OpenMenu {
        aircraft_id: Option<AircraftId>,
        anchor: Point<Pixels>,
    },
    /// Begin a potential aircraft label drag (handled in the shell).
    StartLabelDrag,
    /// Begin a potential map pan or click gesture (resolved on mouse-up via [`decide_click`]).
    StartMapPress { aircraft: Option<AircraftId> },
    /// No action.
    Ignore,
}

/// Raw facts captured by the shell on a map left-button click (mouse-up without drag).
#[derive(Debug, Clone, PartialEq)]
pub struct MapClick {
    pub position: Point<Pixels>,
    pub map_bounds: Bounds<Pixels>,
    pub hit_aircraft: Option<AircraftId>,
}

/// Raw facts captured by the shell on map pointer motion or leave.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapHover {
    /// Cursor position inside the map, or `None` when the pointer left the map bounds.
    pub position: Option<Point<Pixels>>,
    pub map_bounds: Bounds<Pixels>,
    pub control: bool,
}

/// Vector-mode intent produced by a hover or modifier change, if any.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HoverVectorUpdate {
    ControlKeyChanged {
        pressed: bool,
        cursor: Option<Point<Pixels>>,
    },
    UpdateCursor {
        cursor: Option<Point<Pixels>>,
    },
}

impl HoverVectorUpdate {
    #[must_use]
    pub const fn into_intent(self) -> UserIntent {
        match self {
            Self::ControlKeyChanged { pressed, cursor } => {
                UserIntent::Vector(VectorIntent::ControlKeyChanged { pressed, cursor })
            }
            Self::UpdateCursor { cursor } => UserIntent::Vector(VectorIntent::UpdateCursor { cursor }),
        }
    }
}

/// Pure outcome of a non-dragging map hover event.
#[derive(Debug, Clone, PartialEq)]
pub struct HoverOutcome {
    pub vector_update: Option<HoverVectorUpdate>,
    pub hovered_anchor: Option<GroundAnchorId>,
}

/// Decides how a mouse-down event on the map canvas should be handled.
#[must_use]
pub fn decide_press(state: &WorkspaceState, press: MapPress) -> PressOutcome {
    match press.button {
        MapButton::Right => {
            // On macOS, AppKit synthesizes Ctrl+Left-click as MouseButton::Right (and may clear
            // modifiers.control on the event). Whenever Ctrl-hold vectoring is active or Ctrl is
            // held with a vectoring/vectorable target, commit the heading vector instead of
            // opening the context menu.
            let commit_vector = state.is_ctrl_hold_vectoring()
                || (press.control && (state.is_vectoring() || state.has_vectorable_selection()));
            if commit_vector {
                PressOutcome::CommitVector {
                    enter_ctrl_hold: !state.is_vectoring(),
                }
            } else {
                PressOutcome::OpenMenu {
                    aircraft_id: press.hit_aircraft,
                    anchor: press.position,
                }
            }
        }
        MapButton::Left => {
            if state.is_vectoring() || (press.control && state.has_vectorable_selection()) {
                return PressOutcome::CommitVector {
                    enter_ctrl_hold: !state.is_vectoring(),
                };
            }
            let mode = state
                .role()
                .instructor()
                .map(|role| &role.interaction.mode);
            let intercept_anchor = match mode {
                Some(InteractionMode::PickPushback { .. } | InteractionMode::PickLanding { .. }) => {
                    true
                }
                Some(InteractionMode::PickRoute) => state
                    .anchor_at(press.position, press.map_bounds, AnchorFilter::All)
                    .is_some(),
                _ => false,
            };
            if intercept_anchor {
                return PressOutcome::StartMapPress { aircraft: None };
            }
            if press.hit_label {
                PressOutcome::StartLabelDrag
            } else if state.airport_bounds.is_some() {
                PressOutcome::StartMapPress {
                    aircraft: press.hit_aircraft,
                }
            } else {
                PressOutcome::Ignore
            }
        }
        MapButton::Other => PressOutcome::Ignore,
    }
}

/// Decides which core intent a non-dragged left-click on the map canvas produces.
#[must_use]
pub fn decide_click(state: &WorkspaceState, click: MapClick) -> UserIntent {
    let mode = state
        .role()
        .instructor()
        .map(|role| &role.interaction.mode);
    match mode {
        Some(InteractionMode::PickPushback { .. }) => UserIntent::Pushback(PushbackIntent::ClickMap {
            hit_anchor: state.anchor_at(
                click.position,
                click.map_bounds,
                AnchorFilter::PushbackOnly,
            ),
        }),
        Some(InteractionMode::PickLanding { .. }) => UserIntent::ClickLandingMap {
            hit_tdz_anchor: state.anchor_at(click.position, click.map_bounds, AnchorFilter::TdzOnly),
        },
        Some(InteractionMode::PickRoute) => UserIntent::Route(RouteIntent::ClickMap {
            hit_taxi_anchor: state.anchor_at(
                click.position,
                click.map_bounds,
                AnchorFilter::TaxiOnly,
            ),
            hit_aircraft: click.hit_aircraft,
        }),
        _ => UserIntent::SelectAircraft(click.hit_aircraft),
    }
}

/// Decides the core intent for an outside-click while the pushback heading popover is open.
#[must_use]
pub fn decide_pushback_outside_click(
    state: &WorkspaceState,
    position: Point<Pixels>,
    map_bounds: Bounds<Pixels>,
    button: OutsideClickButton,
) -> UserIntent {
    UserIntent::Pushback(PushbackIntent::OutsideClick {
        in_map: map_bounds.contains(&position),
        button,
        hit_pushback_anchor: (button == OutsideClickButton::Left)
            .then(|| state.anchor_at(position, map_bounds, AnchorFilter::PushbackOnly))
            .flatten(),
    })
}

/// Decides vector cursor/Ctrl updates and the hovered anchor ID for a non-dragging map hover.
#[must_use]
pub fn decide_hover(state: &WorkspaceState, hover: MapHover) -> HoverOutcome {
    let vector_update = if state.is_vectoring() || state.has_vectorable_selection() {
        match hover.position {
            None => Some(HoverVectorUpdate::UpdateCursor { cursor: None }),
            Some(pos) if hover.control && !state.is_vectoring() => {
                Some(HoverVectorUpdate::ControlKeyChanged {
                    pressed: true,
                    cursor: Some(pos),
                })
            }
            Some(pos) if !hover.control && state.is_ctrl_hold_vectoring() => {
                Some(HoverVectorUpdate::ControlKeyChanged {
                    pressed: false,
                    cursor: Some(pos),
                })
            }
            Some(pos) => Some(HoverVectorUpdate::UpdateCursor { cursor: Some(pos) }),
        }
    } else {
        None
    };

    let hovered_anchor = hover.position.and_then(|pos| {
        let filter = state.anchor_paint_mode()?.hover_filter()?;
        let index = state.anchor_at(pos, hover.map_bounds, filter)?;
        airport_anchors(state.airport())
            .get(index)
            .map(|anchor| anchor.ground.id.clone())
    });

    HoverOutcome {
        vector_update,
        hovered_anchor,
    }
}

/// Decides whether a modifier-key change should update Ctrl-hold vectoring.
#[must_use]
pub fn decide_modifiers_change(
    state: &WorkspaceState,
    control_pressed: bool,
    cursor: Point<Pixels>,
) -> Option<HoverVectorUpdate> {
    (state.is_vectoring() || state.has_vectorable_selection()).then_some(
        HoverVectorUpdate::ControlKeyChanged {
            pressed: control_pressed,
            cursor: Some(cursor),
        },
    )
}

/// Syncs the cursor position before menu/control-panel actions that may start manual vectoring.
#[must_use]
pub fn cursor_sync_before_action(
    state: &WorkspaceState,
    cursor: Point<Pixels>,
) -> Option<UserIntent> {
    state
        .has_vectorable_selection()
        .then_some(UserIntent::Vector(VectorIntent::UpdateCursor {
            cursor: Some(cursor),
        }))
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{MovementMode, PhysicalAircraftState},
        fixtures::base_aircraft,
        ground::GroundState,
        ids::{AircraftId, SessionHash, SessionId},
        protocol::ServerEvent,
        session::{SessionState, SessionStatus, DEFAULT_TRANSITION_ALTITUDE_FT},
    };
    use gpui::{point, px, size};
    use time::OffsetDateTime;

    use super::*;
    use crate::{
        core::{
            instructor::{
                menu::MenuAction,
                panel::ControlPanelAction,
            },
            map::{
                anchors::airport_anchors,
                camera::{project_map_point, viewport},
            },
            workspace::{RuntimeEvent, WorkspaceConfig},
        },
        sector,
    };

    fn map_bounds() -> Bounds<Pixels> {
        Bounds::new(point(px(0.0), px(0.0)), size(px(1000.0), px(700.0)))
    }

    fn workspace_with_mixed_traffic() -> (WorkspaceState, AircraftId, AircraftId) {
        let dir = tempfile::tempdir().unwrap();
        let include = dir.path().join("Include");
        let anchors = dir.path().join("anchors");
        std::fs::create_dir(&include).unwrap();
        std::fs::create_dir(&anchors).unwrap();
        let manifest = dir.path().join("UKBU.isc");
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.320;30.870;50.370;30.920;RUNWAY;\n",
        )
        .unwrap();
        std::fs::write(
            anchors.join("UKBB.toml"),
            concat!(
                "[[anchors]]\nid = 'PB-1'\nlat = 50.340\nlon = 30.890\n",
                "speed_class = 'standard'\ncapabilities = ['TAXI', 'PUSHBACK_FACING_090']\n",
                "[[anchors]]\nid = 'TWY-A'\nlat = 50.345\nlon = 30.895\n",
                "speed_class = 'main'\ncapabilities = ['TAXI']\n",
                "[[anchors]]\nid = 'RWY-36R-TDZ'\nlat = 50.326\nlon = 30.906\n",
                "speed_class = 'main'\ncapabilities = ['TDZ']\n",
            ),
        )
        .unwrap();
        let loaded = sector::load(&manifest).unwrap();
        let sector_id = loaded.identity.sector_id.clone();

        let mut air = base_aircraft("ac_air", "AUI101", 50.345, 30.895);
        air.physical = PhysicalAircraftState {
            altitude_ft: 2_500.0,
            ground_speed_kt: 180.0,
            air_speed_kt: Some(180.0),
            movement_mode: MovementMode::Airborne,
            ground_state: GroundState::Flight,
            ..PhysicalAircraftState::parked_at(50.345, 30.895, 360.0)
        };
        let mut gnd = base_aircraft("ac_gnd", "AUI202", 50.340, 30.890);
        gnd.physical = PhysicalAircraftState {
            movement_mode: MovementMode::Holding,
            ground_state: GroundState::Cleared,
            ..PhysicalAircraftState::parked_at(50.340, 30.890, 90.0)
        };
        let air_id = air.aircraft_id.clone();
        let gnd_id = gnd.aircraft_id.clone();

        let snapshot = SessionState {
            session_id: SessionId::new("sess_ptr"),
            name: "Pointer".into(),
            session_hash: SessionHash::new("join-P"),
            status: SessionStatus::Running,
            sector_id,
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
            atc_positions: Vec::new(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
            emulated_neighbors: Vec::new(),
            student_position: None,
            trainers: Vec::new(),
            aircraft: vec![air, gnd],
            active_runway: "36R".into(),
            metar: String::new(),
            transition_altitude_ft: DEFAULT_TRANSITION_ALTITUDE_FT,
            server_time: OffsetDateTime::now_utc(),
            revision: 1,
        };

        let mut ws = WorkspaceState::new(WorkspaceConfig::default());
        ws.apply_runtime(RuntimeEvent::StartSectorLoad(manifest));
        ws.apply_runtime(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(loaded)),
        });
        ws.apply_runtime(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot)),
        )));
        ws.apply_user(UserIntent::SelectAircraft(Some(air_id.clone())));
        (ws, air_id, gnd_id)
    }

    fn anchor_screen_point(ws: &WorkspaceState, id: &str, map: Bounds<Pixels>) -> Point<Pixels> {
        let anchors = airport_anchors(ws.airport());
        let anchor = anchors.iter().find(|a| a.id() == id).unwrap();
        let transform = ws.camera.layout(ws.airport_bounds.unwrap(), viewport(map));
        project_map_point(transform, map.origin, anchor.position)
    }

    #[test]
    fn press_matrix_covers_idle_vectoring_and_macos_ctrl_right_click() {
        let (mut ws, air_id, gnd_id) = workspace_with_mixed_traffic();
        let map = map_bounds();
        let cursor = point(px(300.0), px(300.0));

        // Idle + Left on label starts label drag; on empty map starts map press.
        assert_eq!(
            decide_press(
                &ws,
                MapPress {
                    button: MapButton::Left,
                    position: cursor,
                    map_bounds: map,
                    hit_aircraft: Some(air_id.clone()),
                    hit_label: true,
                    control: false,
                }
            ),
            PressOutcome::StartLabelDrag
        );
        assert_eq!(
            decide_press(
                &ws,
                MapPress {
                    button: MapButton::Left,
                    position: cursor,
                    map_bounds: map,
                    hit_aircraft: Some(air_id.clone()),
                    hit_label: false,
                    control: false,
                }
            ),
            PressOutcome::StartMapPress {
                aircraft: Some(air_id.clone())
            }
        );

        // Idle + Ctrl + Left (or macOS Ctrl + Right) with vectorable selection commits vector.
        for button in [MapButton::Left, MapButton::Right] {
            assert_eq!(
                decide_press(
                    &ws,
                    MapPress {
                        button,
                        position: cursor,
                        map_bounds: map,
                        hit_aircraft: None,
                        hit_label: false,
                        control: true,
                    }
                ),
                PressOutcome::CommitVector {
                    enter_ctrl_hold: true
                }
            );
        }

        // Ctrl-hold vectoring + Right-click even with control=false (AppKit cleared modifier) commits.
        ws.apply_user(UserIntent::Vector(VectorIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(cursor),
        }));
        assert_eq!(
            decide_press(
                &ws,
                MapPress {
                    button: MapButton::Right,
                    position: cursor,
                    map_bounds: map,
                    hit_aircraft: Some(air_id.clone()),
                    hit_label: false,
                    control: false,
                }
            ),
            PressOutcome::CommitVector {
                enter_ctrl_hold: false
            }
        );

        // Manual vectoring + Right-click (Ctrl=false) routes to OpenMenu (which cancels vectoring).
        ws.apply_user(UserIntent::Vector(VectorIntent::Cancel));
        ws.apply_user(UserIntent::ControlPanelAction(
            ControlPanelAction::ToggleVectorHeading,
        ));
        assert_eq!(
            decide_press(
                &ws,
                MapPress {
                    button: MapButton::Right,
                    position: cursor,
                    map_bounds: map,
                    hit_aircraft: Some(air_id.clone()),
                    hit_label: false,
                    control: false,
                }
            ),
            PressOutcome::OpenMenu {
                aircraft_id: Some(air_id),
                anchor: cursor,
            }
        );
        // Manual vectoring + Left-click commits vector without entering Ctrl-hold.
        assert_eq!(
            decide_press(
                &ws,
                MapPress {
                    button: MapButton::Left,
                    position: cursor,
                    map_bounds: map,
                    hit_aircraft: None,
                    hit_label: false,
                    control: false,
                }
            ),
            PressOutcome::CommitVector {
                enter_ctrl_hold: false
            }
        );

        // Ground aircraft selected: Ctrl+Right opens menu (not vectorable).
        ws.apply_user(UserIntent::SelectAircraft(Some(gnd_id.clone())));
        assert_eq!(
            decide_press(
                &ws,
                MapPress {
                    button: MapButton::Right,
                    position: cursor,
                    map_bounds: map,
                    hit_aircraft: Some(gnd_id.clone()),
                    hit_label: false,
                    control: true,
                }
            ),
            PressOutcome::OpenMenu {
                aircraft_id: Some(gnd_id),
                anchor: cursor,
            }
        );
    }

    #[test]
    fn click_and_hover_resolve_mode_specific_anchors_and_only_match_mode_filter() {
        let (mut ws, air_id, gnd_id) = workspace_with_mixed_traffic();
        let map = map_bounds();
        let pb_pt = anchor_screen_point(&ws, "PB-1", map);
        let twy_pt = anchor_screen_point(&ws, "TWY-A", map);
        let tdz_pt = anchor_screen_point(&ws, "RWY-36R-TDZ", map);

        // Idle hover reports any anchor ID under cursor and None off-anchor.
        let hover_twy = decide_hover(
            &ws,
            MapHover {
                position: Some(twy_pt),
                map_bounds: map,
                control: false,
            },
        );
        assert_eq!(hover_twy.hovered_anchor, Some(GroundAnchorId::new("TWY-A")));

        let hover_empty = decide_hover(
            &ws,
            MapHover {
                position: Some(point(px(10.0), px(10.0))),
                map_bounds: map,
                control: false,
            },
        );
        assert_eq!(hover_empty.hovered_anchor, None);

        // Pushback mode: only pushback-capable anchors hover and resolve on click.
        ws.apply_user(UserIntent::SelectAircraft(Some(gnd_id.clone())));
        ws.apply_user(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(gnd_id),
            anchor: point(px(100.0), px(100.0)),
        });
        ws.apply_user(UserIntent::ChooseAircraftMenuAction(
            MenuAction::Pushback {
                with_startup: false,
            },
        ));
        assert_eq!(
            decide_hover(
                &ws,
                MapHover {
                    position: Some(twy_pt),
                    map_bounds: map,
                    control: false,
                }
            )
            .hovered_anchor,
            None
        );
        assert_eq!(
            decide_hover(
                &ws,
                MapHover {
                    position: Some(pb_pt),
                    map_bounds: map,
                    control: false,
                }
            )
            .hovered_anchor,
            Some(GroundAnchorId::new("PB-1"))
        );
        assert!(matches!(
            decide_click(
                &ws,
                MapClick {
                    position: pb_pt,
                    map_bounds: map,
                    hit_aircraft: None,
                }
            ),
            UserIntent::Pushback(PushbackIntent::ClickMap { hit_anchor: Some(0) })
        ));

        // Landing pick mode: only TDZ anchors hover and resolve on click.
        ws.apply_user(UserIntent::SelectAircraft(Some(air_id)));
        ws.apply_user(UserIntent::ControlPanelAction(
            ControlPanelAction::PickLanding(atc_shared::aircraft::LandingOption::FullStop),
        ));
        assert_eq!(
            decide_hover(
                &ws,
                MapHover {
                    position: Some(twy_pt),
                    map_bounds: map,
                    control: false,
                }
            )
            .hovered_anchor,
            None
        );
        assert_eq!(
            decide_hover(
                &ws,
                MapHover {
                    position: Some(tdz_pt),
                    map_bounds: map,
                    control: false,
                }
            )
            .hovered_anchor,
            Some(GroundAnchorId::new("RWY-36R-TDZ"))
        );
        assert!(matches!(
            decide_click(
                &ws,
                MapClick {
                    position: tdz_pt,
                    map_bounds: map,
                    hit_aircraft: None,
                }
            ),
            UserIntent::ClickLandingMap {
                hit_tdz_anchor: Some(2)
            }
        ));
    }
}
