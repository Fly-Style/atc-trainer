use crate::ids::SectorId;
use serde::{Deserialize, Serialize};

/// Content-derived identity of a local sector package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectorIdentity {
    pub sector_id: SectorId,
    pub name: String,
}

pub const BUILTIN_SECTOR_ID: &str = "airport_v1";
pub const BUILTIN_SECTOR_NAME: &str = "Training Airport";
