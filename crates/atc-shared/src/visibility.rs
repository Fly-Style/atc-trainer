//! Shared controlled airspace visibility volumes per student ATC position type.
//!
//! Single owner for horizontal range and vertical ceiling bounds used by both the
//! server's departure-removal boundary and the client's student traffic filter.

use crate::aircraft::PhysicalAircraftState;
use crate::geo::distance_nm;
use crate::ground::GroundState;
use crate::role::StudentPositionType;

/// Controlled aerodrome visibility volume for a student position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlledVolume {
    /// Horizontal radius in nautical miles from the aerodrome reference point.
    pub range_nm: f64,
    /// Vertical ceiling in field-relative feet (`0.0` indicates a surface-only position).
    pub ceiling_ft: f32,
}

impl ControlledVolume {
    /// Surface-only aerodrome control volume for `DEL` and `GND` positions.
    pub const SURFACE: Self = Self {
        range_nm: 5.0,
        ceiling_ft: 0.0,
    };

    /// Aerodrome Tower (`TWR`) control volume (`15 NM` / `5,000 ft`).
    pub const TOWER: Self = Self {
        range_nm: 15.0,
        ceiling_ft: 5_000.0,
    };

    /// Return the controlled visibility volume for `position`.
    #[must_use]
    pub const fn for_position(position: StudentPositionType) -> Self {
        match position {
            StudentPositionType::Del | StudentPositionType::Gnd => Self::SURFACE,
            StudentPositionType::Twr => Self::TOWER,
        }
    }

    /// Return the airborne departure boundary for a session's student position.
    ///
    /// `DEL` and `GND` positions do not own airborne airspace, so departures use the
    /// Tower aerodrome volume until higher-sector positions are introduced.
    #[must_use]
    pub const fn for_departures(position: Option<StudentPositionType>) -> Self {
        match position {
            Some(StudentPositionType::Del | StudentPositionType::Gnd | StudentPositionType::Twr)
            | None => Self::TOWER,
        }
    }

    /// True if this volume covers surface traffic only (hiding airborne `GroundState::Flight`).
    #[must_use]
    pub const fn is_surface_only(self) -> bool {
        self.ceiling_ft <= 0.0
    }

    /// Report whether `physical` lies inside this controlled volume relative to `origin` (`(lat, lon)`).
    #[must_use]
    pub fn contains(self, origin: Option<(f64, f64)>, physical: &PhysicalAircraftState) -> bool {
        if self.is_surface_only() {
            return !matches!(physical.ground_state, GroundState::Flight);
        }
        physical.altitude_ft <= self.ceiling_ft
            && origin.is_none_or(|aerodrome| {
                distance_nm(aerodrome, (physical.lat_deg, physical.lon_deg)) <= self.range_nm
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_student_positions_to_surface_and_tower_volumes() {
        assert!(ControlledVolume::for_position(StudentPositionType::Del).is_surface_only());
        assert!(ControlledVolume::for_position(StudentPositionType::Gnd).is_surface_only());
        let twr = ControlledVolume::for_position(StudentPositionType::Twr);
        assert!(!twr.is_surface_only());
        assert_eq!(twr, ControlledVolume::TOWER);
        assert_eq!(twr.range_nm, 15.0);
        assert_eq!(twr.ceiling_ft, 5_000.0);
    }

    #[test]
    fn tower_volume_checks_altitude_and_distance_from_origin() {
        let origin = Some((50.0, 30.0));
        let mut inside = PhysicalAircraftState::parked_at(50.0 + 14.9 / 60.0, 30.0, 360.0);
        inside.ground_state = GroundState::Flight;
        inside.altitude_ft = 5_000.0;
        assert!(ControlledVolume::TOWER.contains(origin, &inside));
        assert!(!ControlledVolume::SURFACE.contains(origin, &inside));

        let mut too_high = inside.clone();
        too_high.altitude_ft = 5_001.0;
        assert!(!ControlledVolume::TOWER.contains(origin, &too_high));

        let mut too_far = inside;
        too_far.lat_deg = 50.0 + 15.1 / 60.0;
        too_far.altitude_ft = 2_000.0;
        assert!(!ControlledVolume::TOWER.contains(origin, &too_far));
        assert!(ControlledVolume::TOWER.contains(None, &too_far));
    }
}
