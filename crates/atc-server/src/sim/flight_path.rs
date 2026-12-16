use atc_shared::aircraft::{FlightPath, MovementMode, PhysicalAircraftState, TargetAltitude};

use super::kinematics::{
    locate_aircraft, normalize_heading_f32, sanitize_speed, LocalPlane, ARRIVAL_TOLERANCE_M,
    METRES_PER_SECOND_PER_KNOT,
};
use super::MotionNext;

const MIN_FLIGHT_PATH_SPEED_KT: f64 = 1.0;

#[derive(Debug)]
struct FlightLeg {
    plane: LocalPlane,
    delta: [f64; 2],
    end_lat_lon: [f64; 2],
    distance_m: f64,
    target_altitude: TargetAltitude,
    heading_deg: f32,
    start_alt_ft: f32,
    target_speed_kt: f32,
}

#[derive(Debug)]
pub(super) struct FlightPathMotion {
    legs: Vec<FlightLeg>,
    current_leg: usize,
    progress_m: f64,
}

impl FlightPathMotion {
    pub(super) fn new(aircraft: &PhysicalAircraftState, path: &FlightPath) -> Self {
        let mut legs = Vec::with_capacity(path.points.len());
        let [mut lat_deg, mut lon_deg] = [aircraft.lat_deg, aircraft.lon_deg];
        let mut start_alt_ft = if aircraft.altitude_ft.is_finite() {
            aircraft.altitude_ft
        } else {
            0.0
        };

        for point in &path.points {
            // A leg-local origin wraps each longitude delta independently of earlier legs.
            let scale_lat_deg = f64::midpoint(lat_deg, point.lat_deg);
            let plane = LocalPlane::with_scale_at_latitude(lat_deg, lon_deg, scale_lat_deg);
            let delta @ [east, north] = plane.project(point.lat_deg, point.lon_deg);
            let distance_m = east.hypot(north);
            legs.push(FlightLeg {
                plane,
                delta,
                end_lat_lon: [point.lat_deg, point.lon_deg],
                distance_m,
                target_altitude: point.target_altitude,
                heading_deg: normalize_heading_f32(east.atan2(north).to_degrees()),
                start_alt_ft,
                target_speed_kt: sanitize_speed(point.target_speed_kt) as f32,
            });
            [lat_deg, lon_deg] = [point.lat_deg, point.lon_deg];
            start_alt_ft = match point.target_altitude {
                TargetAltitude::Gnd => 0.0,
                TargetAltitude::MslFt { value_ft } => value_ft as f32,
            };
        }

        Self {
            legs,
            current_leg: 0,
            progress_m: 0.0,
        }
    }

    /// Advance the flight path by `dt_secs` and return `MotionNext::Idle` when all legs complete.
    pub(super) fn step(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
    ) -> MotionNext {
        let mut remaining_dt = dt_secs;
        while self.current_leg < self.legs.len() && remaining_dt > 0.0 {
            let leg = &self.legs[self.current_leg];
            let speed_kt = f64::from(leg.target_speed_kt).max(MIN_FLIGHT_PATH_SPEED_KT);
            let speed_mps = speed_kt * METRES_PER_SECOND_PER_KNOT;
            let remaining_m = leg.distance_m - self.progress_m;
            let step_m = speed_mps * remaining_dt;
            if leg.distance_m > ARRIVAL_TOLERANCE_M {
                aircraft.heading_deg = leg.heading_deg;
            }

            if step_m + ARRIVAL_TOLERANCE_M >= remaining_m {
                remaining_dt = (remaining_dt - remaining_m / speed_mps).max(0.0);
                [aircraft.lat_deg, aircraft.lon_deg] = leg.end_lat_lon;
                apply_leg_kinematics(aircraft, leg, 1.0);
                self.current_leg += 1;
                self.progress_m = 0.0;
            } else {
                self.progress_m += step_m;
                let fraction = self.progress_m / leg.distance_m;
                locate_aircraft(leg.plane, leg.delta.map(|delta| delta * fraction), aircraft);
                apply_leg_kinematics(aircraft, leg, fraction);
                break;
            }
        }

        if self.current_leg >= self.legs.len() {
            MotionNext::Idle
        } else {
            MotionNext::Stay
        }
    }
}

fn apply_leg_kinematics(aircraft: &mut PhysicalAircraftState, leg: &FlightLeg, fraction: f64) {
    aircraft.ground_speed_kt = leg.target_speed_kt;
    match leg.target_altitude {
        TargetAltitude::Gnd => {
            aircraft.altitude_ft = 0.0;
            aircraft.air_speed_kt = None;
        }
        TargetAltitude::MslFt { value_ft } => {
            aircraft.movement_mode = MovementMode::Airborne;
            aircraft.altitude_ft =
                (value_ft as f32 - leg.start_alt_ft).mul_add(fraction as f32, leg.start_alt_ft);
            aircraft.air_speed_kt = Some(leg.target_speed_kt);
        }
    }
}
