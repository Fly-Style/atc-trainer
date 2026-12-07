//! atc-shared — protocol DTOs, domain enums, scenario file types, validation helpers.
//!
//! This crate must not depend on any runtime or UI code. It is consumed by
//! `atc-server`, `atc-client`, and `atc-test-support`.

pub mod ids;
pub mod role;
pub mod session;
pub mod aircraft;
pub mod ground;
pub mod performance;
pub mod sector;
pub mod scenario;
pub mod protocol;
pub mod validation;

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
pub use sector::*;
pub use scenario::*;
pub use protocol::*;
