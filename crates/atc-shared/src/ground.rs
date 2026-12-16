use serde::{Deserialize, Deserializer, Serialize};

use crate::ids::GroundAnchorId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorSpeedClass {
    #[default]
    Standard,
    Main,
}

impl AnchorSpeedClass {
    #[must_use]
    pub const fn speed_kt(self) -> f32 {
        match self {
            Self::Standard => 15.0,
            Self::Main => 30.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "facing_deg", rename_all = "snake_case")]
pub enum AnchorCapability {
    Taxi,
    PushbackFacing(#[serde(deserialize_with = "deserialize_facing_deg")] u16),
    /// Takeoff entrypoint on a runway.
    Tora,
    /// Touchdown zone where airborne aircraft touch down and transition to ground movement.
    Tdz,
}

/// Normalized airport anchor carried in the session catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundAnchor {
    pub id: GroundAnchorId,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub speed_class: AnchorSpeedClass,
    pub capabilities: Vec<AnchorCapability>,
}

impl GroundAnchor {
    /// Validate anchor ID, WGS84 coordinates, non-empty unique capabilities, and facing bounds.
    ///
    /// # Errors
    ///
    /// Returns a static human-readable reason when any invariant is violated.
    pub fn validate(&self) -> Result<(), &'static str> {
        let id = self.id.as_str();
        if id.is_empty() || id.trim() != id || id.chars().any(char::is_control) {
            return Err("use a non-empty ID without control characters");
        }
        if !crate::validation::is_valid_coordinates(self.lat_deg, self.lon_deg) {
            return Err("use valid WGS84 latitude and longitude in degrees");
        }
        if self.capabilities.is_empty() {
            return Err("capabilities must contain at least one token");
        }
        for (idx, capability) in self.capabilities.iter().enumerate() {
            if let AnchorCapability::PushbackFacing(facing) = *capability {
                if facing >= 360 {
                    return Err("use a PUSHBACK_FACING_XXX heading from 000 through 359");
                }
            }
            if self.capabilities[..idx].contains(capability) {
                return Err("use unique capability tokens on each anchor");
            }
        }
        Ok(())
    }
}

/// Instructor-owned operational state, independent of student label marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundState {
    New,
    Cleared,
    Pushback,
    Startup,
    TaxiOut,
    DepReady,
    Arrived,
    TaxiIn,
    Shutdown,
    Flight,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushbackPlan {
    pub anchor_id: GroundAnchorId,
    #[serde(deserialize_with = "deserialize_facing_deg")]
    pub facing_deg: u16,
    pub with_startup: bool,
}

pub(crate) fn deserialize_facing_deg<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<u16, D::Error> {
    let heading = u16::deserialize(deserializer)?;
    if heading >= 360 {
        return Err(serde::de::Error::custom(
            "true-north facing_deg must be in 0..=359",
        ));
    }
    Ok(heading)
}

/// Round route corners over 8° in local east/north metres, preserving the endpoints.
/// Coincident legs and exact reversals keep their original vertex.
#[must_use]
pub fn bounded_corner_fillet_polyline(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut rounded = Vec::with_capacity(points.len());
    let Some(&start) = points.first() else {
        return rounded;
    };
    rounded.push(start);
    for &[from, corner, to] in points.array_windows::<3>() {
        append_bounded_corner_fillet(from, corner, to, &mut rounded);
    }
    if points.len() > 1 {
        rounded.push(points[points.len() - 1]);
    }
    rounded
}

/// Append the rounded points for one corner and report whether the arc turns more than 25°.
pub fn append_bounded_corner_fillet(
    from: [f64; 2],
    corner: [f64; 2],
    to: [f64; 2],
    points: &mut Vec<[f64; 2]>,
) -> bool {
    let incoming = [corner[0] - from[0], corner[1] - from[1]];
    let outgoing = [to[0] - corner[0], to[1] - corner[1]];
    let incoming_len = incoming[0].hypot(incoming[1]);
    let outgoing_len = outgoing[0].hypot(outgoing[1]);
    let shorter_leg = incoming_len.min(outgoing_len);
    if shorter_leg == 0.0 {
        points.push(corner);
        return false;
    }
    let [ix, iy] = incoming.map(|axis| axis / incoming_len);
    let [ox, oy] = outgoing.map(|axis| axis / outgoing_len);
    let turn = (ix * oy - iy * ox).atan2(ix * ox + iy * oy);
    let angle = turn.abs();
    if !angle.is_finite() || angle <= 8_f64.to_radians() || angle >= std::f64::consts::PI {
        points.push(corner);
        return false;
    }

    // Tangent distance is R * tan(turn / 2). Cap the distance before sampling the arc.
    let half_turn_tan = (angle / 2.0).tan();
    let trim = (20.0 * half_turn_tan).min(0.35 * shorter_leg);
    let radius = trim / half_turn_tan;
    let entry = [corner[0] - trim * ix, corner[1] - trim * iy];
    let offset = [radius * turn.signum() * iy, -radius * turn.signum() * ix];
    let segments = (angle / 5_f64.to_radians()).ceil() as u32;

    points.push(entry);
    for step in 1..segments {
        let (sin, cos) = (turn * f64::from(step) / f64::from(segments)).sin_cos();
        points.push([
            entry[0] + offset[0] * (cos - 1.0) - offset[1] * sin,
            entry[1] + offset[0] * sin + offset[1] * (cos - 1.0),
        ]);
    }
    points.push([corner[0] + trim * ox, corner[1] + trim * oy]);
    angle > 25_f64.to_radians()
}
