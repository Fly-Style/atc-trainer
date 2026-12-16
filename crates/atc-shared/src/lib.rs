//! atc-shared — protocol DTOs, domain enums, scenario file types, validation helpers.
//!
//! This crate must not depend on any runtime or UI code. It is consumed by
//! `atc-server`, `atc-client`, and `atc-test-support`.

pub mod ids;
pub mod role;
pub mod session;
pub mod aircraft;
pub mod geo;
pub mod ground;
pub mod pattern;
pub mod performance;
pub mod rules;
pub mod runway;
pub mod sector;
pub mod scenario;
pub mod protocol;
pub mod validation;
pub mod visibility;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;

pub use ids::*;
pub use role::*;
pub use session::*;
pub use aircraft::*;
pub use performance::{
    AircraftPerformance, A320_PERFORMANCE, B737_800_PERFORMANCE, B77W_PERFORMANCE, C172_PERFORMANCE,
};
pub use ground::{
    AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState, PushbackPlan,
    bounded_corner_fillet_polyline,
};
pub use pattern::{
    DEFAULT_BASE_EXTENSION_NM, DEFAULT_DOWNWIND_OFFSET_NM, DEFAULT_PATTERN_HEIGHT_FT,
    DEFAULT_UPWIND_EXTENSION_NM, OVERHEAD_JOIN_HEIGHT_FT, PatternDeparture, PatternDirection,
    PatternJoinMode, PatternLeg, PatternManeuver, TrafficPatternDefinition, TrafficPatternGeometry,
    TrafficPatternState, UPWIND_TURN_MIN_HEIGHT_FT, VfrReportingPoint,
};
pub use runway::{
    Runway, RunwayCatalog, RunwayDesignator, RunwaySide, RunwayThresholdCoords, TORA_TOLERANCE_M,
};
pub use sector::*;
pub use scenario::*;
pub use protocol::*;
pub use visibility::ControlledVolume;
