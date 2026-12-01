use atc_shared::aircraft::{MovementMode, PhysicalAircraftState};
use atc_shared::ground::{
    append_bounded_corner_fillet, bounded_corner_fillet_polyline, AnchorSpeedClass, GroundAnchor,
    GroundState, PushbackPlan,
};

pub const SIM_TICK_SECS: f64 = 1.0;

const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;
const METRES_PER_SECOND_PER_KNOT: f64 = 1852.0 / 3600.0;
const TAXI_ACCEL_KT_PER_SEC: f64 = 2.5;
const TAXI_BRAKE_KT_PER_SEC: f64 = 3.5;
const TURN_SPEED_KT: f64 = 10.0;
const PUSHBACK_SPEED_KT: f64 = 4.0;
const MAX_TOW_SPEED_KT: f64 = 7.5;
const PUSHBACK_TURN_RADIUS_M: f64 = 12.0;
const PUSHBACK_ACCEL_KT_PER_SEC: f64 = 2.0;
const PUSHBACK_TURN_DEG_PER_SEC: f64 = 12.0;
const OCCUPIED_SPEED_KT: f32 = 0.1;
const OCCUPIED_RADIUS_M: f64 = 25.0;
const OCCUPIED_STANDOFF_M: f64 = 35.0;
const ARRIVAL_TOLERANCE_M: f64 = 0.000_01;

/// Per-aircraft ground movement state. Cache the trajectory until a route is replaced.
/// The session owns one instance per aircraft; no runtime or wall clock is used here.
#[derive(Debug, Default)]
pub struct GroundMotion {
    active: ActiveMotion,
}

#[derive(Debug, Default)]
enum ActiveMotion {
    #[default]
    Idle,
    Taxi(Box<TaxiRoute>),
    Pushback(Box<PushbackMotion>),
}

impl GroundMotion {
    /// Commit a new taxi trajectory only after checking the occupied-anchor standoff.
    #[must_use]
    pub(crate) fn start_taxi<'a>(
        aircraft: &mut PhysicalAircraftState,
        route: &[&GroundAnchor],
        catalog: &[GroundAnchor],
        others: impl Iterator<Item = &'a PhysicalAircraftState> + Clone,
    ) -> Option<Self> {
        let taxi = TaxiRoute::new(aircraft, route, catalog);
        if taxi.first_occupied(others, OCCUPIED_STANDOFF_M).is_some() {
            return None;
        }
        aircraft.active_ground_route.clear();
        aircraft
            .active_ground_route
            .extend(route.iter().map(|anchor| anchor.id.clone()));
        aircraft.auto_stopped_for_occupancy = false;
        aircraft.movement_mode = MovementMode::Taxiing;
        Some(Self {
            active: ActiveMotion::Taxi(Box::new(taxi)),
        })
    }

    /// Replace both the active anchor list and its trajectory with already validated anchors.
    /// Clearing a moving route retains its trajectory until braking finishes.
    pub fn replace_route(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        route: &[&GroundAnchor],
        catalog: &[GroundAnchor],
    ) {
        aircraft.active_ground_route.clear();
        aircraft
            .active_ground_route
            .extend(route.iter().map(|anchor| anchor.id.clone()));
        aircraft.auto_stopped_for_occupancy = false;
        if route.is_empty() {
            if aircraft.movement_mode == MovementMode::Taxiing {
                if let ActiveMotion::Taxi(active_route) = &mut self.active {
                    active_route.stop_requested = true;
                }
            } else {
                self.active = ActiveMotion::Idle;
            }
            return;
        }

        self.active = ActiveMotion::Taxi(Box::new(TaxiRoute::new(aircraft, route, catalog)));
    }

    /// Start an atomic pushback to an already validated anchor and facing heading.
    pub fn start_pushback(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        anchor: &GroundAnchor,
        plan: PushbackPlan,
    ) {
        aircraft.active_pushback = Some(plan.clone());
        aircraft.movement_mode = MovementMode::Pushback;
        self.active = ActiveMotion::Pushback(Box::new(PushbackMotion::new(aircraft, anchor, plan)));
    }

    /// Request finite braking. Unvisited anchors remain available for resuming.
    pub fn request_stop(&mut self) {
        if let ActiveMotion::Taxi(route) = &mut self.active {
            route.stop_requested = true;
        }
    }

    /// Start or resume a loaded route if no occupied anchor is within the standoff distance.
    /// The command handler owns operational-state validation and transitions.
    #[must_use]
    pub fn resume<'a>(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        others: impl Iterator<Item = &'a PhysicalAircraftState> + Clone,
    ) -> bool {
        let ActiveMotion::Taxi(route) = &mut self.active else {
            return false;
        };
        if aircraft.active_ground_route.is_empty()
            || aircraft.movement_mode == MovementMode::Taxiing
            || route.first_occupied(others, OCCUPIED_STANDOFF_M).is_some()
        {
            return false;
        }

        route.stop_requested = false;
        aircraft.auto_stopped_for_occupancy = false;
        aircraft.movement_mode = MovementMode::Taxiing;
        true
    }

    /// Advance pushback or taxiing and report whether the physical state changed.
    /// Pass the other aircraft as observed at the start of the tick, excluding this aircraft.
    pub fn step<'a>(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        catalog: &[GroundAnchor],
        others: impl Iterator<Item = &'a PhysicalAircraftState> + Clone,
        dt_secs: f64,
    ) -> bool {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return false;
        }

        match aircraft.movement_mode {
            MovementMode::Pushback => {
                let Some(plan) = &aircraft.active_pushback else {
                    self.active = ActiveMotion::Idle;
                    return false;
                };
                let needs_rebuild = !matches!(
                    &self.active,
                    ActiveMotion::Pushback(pushback) if pushback.matches_plan(plan)
                );
                if needs_rebuild {
                    let Some(anchor) = catalog.iter().find(|anchor| {
                        anchor
                            .id
                            .as_str()
                            .eq_ignore_ascii_case(plan.anchor_id.as_str())
                    }) else {
                        self.active = ActiveMotion::Idle;
                        return false;
                    };
                    self.active = ActiveMotion::Pushback(Box::new(PushbackMotion::new(
                        aircraft,
                        anchor,
                        plan.clone(),
                    )));
                }
                if let ActiveMotion::Pushback(pushback) = &mut self.active {
                    pushback.step(
                        aircraft,
                        f64::from(plan.facing_deg % 360),
                        plan.with_startup,
                        dt_secs,
                    );
                }
                if aircraft.active_pushback.is_none() {
                    self.active = ActiveMotion::Idle;
                }
                true
            }
            MovementMode::Taxiing => {
                let changed = match &mut self.active {
                    ActiveMotion::Taxi(route) => {
                        let changed = route.step(aircraft, others, dt_secs);
                        if aircraft.movement_mode == MovementMode::Holding {
                            route.stop_requested = false;
                        }
                        changed
                    }
                    ActiveMotion::Idle | ActiveMotion::Pushback(_) => false,
                };
                if aircraft.movement_mode == MovementMode::Holding
                    && aircraft.active_ground_route.is_empty()
                {
                    self.active = ActiveMotion::Idle;
                }
                changed
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct LocalPlane {
    lat_deg: f64,
    lon_deg: f64,
    east_scale: f64,
}

impl LocalPlane {
    fn at(lat_deg: f64, lon_deg: f64) -> Self {
        Self {
            lat_deg,
            lon_deg,
            east_scale: (METRES_PER_DEGREE * lat_deg.to_radians().cos()).max(f64::EPSILON),
        }
    }

    fn project(self, lat_deg: f64, lon_deg: f64) -> [f64; 2] {
        let lon_delta = wrap_longitude(lon_deg - self.lon_deg);
        [
            lon_delta * self.east_scale,
            (lat_deg - self.lat_deg) * METRES_PER_DEGREE,
        ]
    }

    fn locate(self, [east, north]: [f64; 2], aircraft: &mut PhysicalAircraftState) {
        aircraft.lat_deg = self.lat_deg + north / METRES_PER_DEGREE;
        aircraft.lon_deg = wrap_longitude(self.lon_deg + east / self.east_scale);
    }
}

fn wrap_longitude(degrees: f64) -> f64 {
    if (-180.0..=180.0).contains(&degrees) {
        degrees
    } else {
        (degrees + 180.0).rem_euclid(360.0) - 180.0
    }
}

fn normalize_heading_f32(degrees: f64) -> f32 {
    if !degrees.is_finite() {
        return 0.0;
    }
    (degrees.rem_euclid(360.0) as f32).rem_euclid(360.0)
}

fn sanitize_speed(speed_kt: f32) -> f64 {
    let speed = f64::from(speed_kt);
    if speed.is_finite() {
        speed.max(0.0)
    } else {
        0.0
    }
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[derive(Debug)]
struct RouteSample {
    point: [f64; 2],
    distance_m: f64,
    incoming_speed_kt: f64,
}

#[derive(Debug)]
struct Trajectory {
    samples: Vec<RouteSample>,
    progress_m: f64,
}

impl Trajectory {
    fn new(capacity: usize) -> Self {
        Self {
            samples: Vec::with_capacity(capacity),
            progress_m: 0.0,
        }
    }

    fn append_sample(&mut self, point: [f64; 2], incoming_speed_kt: f64) -> f64 {
        let distance_m = if let Some(previous) = self.samples.last() {
            let length = distance(previous.point, point);
            let next_distance = previous.distance_m + length;
            if !next_distance.is_finite() || next_distance <= previous.distance_m {
                return previous.distance_m;
            }
            next_distance
        } else {
            0.0
        };
        self.samples.push(RouteSample {
            point,
            distance_m,
            incoming_speed_kt,
        });
        distance_m
    }

    fn length(&self) -> f64 {
        self.samples.last().map_or(0.0, |sample| sample.distance_m)
    }

    fn sample_end(&self) -> usize {
        self.samples
            .partition_point(|sample| sample.distance_m <= self.progress_m)
            .min(self.samples.len().saturating_sub(1))
    }

    fn locate_position(
        &self,
        plane: LocalPlane,
        aircraft: &mut PhysicalAircraftState,
    ) -> Option<[f64; 2]> {
        let end = self.sample_end();
        if end == 0 {
            return None;
        }
        let before = &self.samples[end - 1];
        let after = &self.samples[end];
        let fraction =
            (self.progress_m - before.distance_m) / (after.distance_m - before.distance_m);
        let tangent = [
            after.point[0] - before.point[0],
            after.point[1] - before.point[1],
        ];
        plane.locate(
            [
                before.point[0] + tangent[0] * fraction,
                before.point[1] + tangent[1] * fraction,
            ],
            aircraft,
        );
        Some(tangent)
    }

    fn locate(&self, plane: LocalPlane, aircraft: &mut PhysicalAircraftState, reverse: bool) {
        let Some([east, north]) = self.locate_position(plane, aircraft) else {
            return;
        };
        let heading = east.atan2(north).to_degrees();
        aircraft.heading_deg = normalize_heading_f32(heading + if reverse { 180.0 } else { 0.0 });
    }
}

#[derive(Debug)]
struct RouteAnchor {
    point: [f64; 2],
    distance_m: f64,
}

#[derive(Debug)]
struct TaxiRoute {
    plane: LocalPlane,
    trajectory: Trajectory,
    anchors: Vec<RouteAnchor>,
    next_anchor: usize,
    final_lat_lon: [f64; 2],
    stop_requested: bool,
}

impl TaxiRoute {
    fn new(
        aircraft: &PhysicalAircraftState,
        route: &[&GroundAnchor],
        catalog: &[GroundAnchor],
    ) -> Self {
        let plane = LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg);
        let mut from = [0.0; 2];
        let mut previous_class = catalog
            .iter()
            .find(|anchor| {
                distance([0.0; 2], plane.project(anchor.lat_deg, anchor.lon_deg))
                    <= ARRIVAL_TOLERANCE_M
            })
            .map_or(AnchorSpeedClass::Standard, |anchor| anchor.speed_class);

        let mut result = Self {
            plane,
            trajectory: Trajectory::new(route.len() + 1),
            anchors: Vec::with_capacity(route.len()),
            next_anchor: 0,
            final_lat_lon: [aircraft.lat_deg, aircraft.lon_deg],
            stop_requested: false,
        };
        result.trajectory.append_sample(from, 0.0);

        let mut arc = Vec::new();
        for (index, anchor) in route.iter().enumerate() {
            let point = plane.project(anchor.lat_deg, anchor.lon_deg);
            let incoming_speed = leg_speed(previous_class, anchor.speed_class);
            let anchor_distance = if let Some(next) = route.get(index + 1) {
                arc.clear();
                let to = plane.project(next.lat_deg, next.lon_deg);
                let tight = append_bounded_corner_fillet(from, point, to, &mut arc);
                let outgoing_speed = leg_speed(anchor.speed_class, next.speed_class);
                let middle = arc.len() / 2;
                let mut anchor_distance = result.trajectory.length();
                for (sample, &point) in arc.iter().enumerate() {
                    let speed = if tight && sample != 0 {
                        TURN_SPEED_KT
                    } else if sample <= middle {
                        incoming_speed
                    } else {
                        outgoing_speed
                    };
                    let length = result.trajectory.append_sample(point, speed);
                    if sample == middle {
                        anchor_distance = length;
                    }
                }
                anchor_distance
            } else {
                result.final_lat_lon = [anchor.lat_deg, anchor.lon_deg];
                result.trajectory.append_sample(point, incoming_speed)
            };
            result.anchors.push(RouteAnchor {
                point,
                distance_m: anchor_distance,
            });
            from = point;
            previous_class = anchor.speed_class;
        }
        result
    }

    fn first_occupied<'a>(
        &self,
        others: impl Iterator<Item = &'a PhysicalAircraftState> + Clone,
        lookahead_m: f64,
    ) -> Option<usize> {
        // Closely spaced anchors can become next within one braking distance.
        self.anchors[self.next_anchor..]
            .iter()
            .take_while(|anchor| {
                anchor.distance_m - self.trajectory.progress_m <= lookahead_m + ARRIVAL_TOLERANCE_M
            })
            .position(|anchor| occupied(self.plane, anchor.point, others.clone()))
            .map(|offset| self.next_anchor + offset)
    }

    fn speed_limit(&self, current: f64, stop_at: f64, dt_secs: f64) -> f64 {
        let sample_end = self.trajectory.sample_end();
        let mut limit = self.trajectory.samples[sample_end]
            .incoming_speed_kt
            .min(braking_limit(
                stop_at - self.trajectory.progress_m,
                0.0,
                current,
                TAXI_BRAKE_KT_PER_SEC,
                dt_secs,
            ));
        for [before, after] in self.trajectory.samples[sample_end..].array_windows::<2>() {
            let distance = before.distance_m - self.trajectory.progress_m;
            let stopping_limit =
                braking_limit(distance, 0.0, current, TAXI_BRAKE_KT_PER_SEC, dt_secs);
            if stopping_limit >= limit {
                break;
            }
            limit = limit.min(braking_limit(
                distance,
                after.incoming_speed_kt,
                current,
                TAXI_BRAKE_KT_PER_SEC,
                dt_secs,
            ));
        }
        limit
    }

    fn step<'a>(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        others: impl Iterator<Item = &'a PhysicalAircraftState> + Clone,
        dt_secs: f64,
    ) -> bool {
        let stop_requested = self.stop_requested;
        let speed = sanitize_speed(aircraft.ground_speed_kt);
        let accelerating_speed = speed + TAXI_ACCEL_KT_PER_SEC * dt_secs;
        let braking_distance = (accelerating_speed * dt_secs
            + accelerating_speed.powi(2) / (2.0 * TAXI_BRAKE_KT_PER_SEC))
            * METRES_PER_SECOND_PER_KNOT;
        let blocked = if aircraft.active_ground_route.is_empty() {
            None
        } else {
            self.first_occupied(others, OCCUPIED_STANDOFF_M + braking_distance)
        };
        let stop_at = blocked.map_or(self.trajectory.length(), |index| {
            (self.anchors[index].distance_m - OCCUPIED_STANDOFF_M).max(self.trajectory.progress_m)
        });
        let target = if stop_requested {
            0.0
        } else {
            self.speed_limit(speed, stop_at, dt_secs)
        };
        let (next_speed, travel) = advance_speed(
            speed,
            target,
            TAXI_ACCEL_KT_PER_SEC,
            TAXI_BRAKE_KT_PER_SEC,
            dt_secs,
        );

        let previous_progress = self.trajectory.progress_m;
        self.trajectory.progress_m = (previous_progress + travel).min(stop_at);
        if next_speed == 0.0 && stop_at - self.trajectory.progress_m <= ARRIVAL_TOLERANCE_M {
            self.trajectory.progress_m = stop_at;
        }
        if self.trajectory.progress_m > previous_progress {
            self.trajectory.locate(self.plane, aircraft, false);
        }
        let arrived = blocked.is_none() && self.trajectory.progress_m >= self.trajectory.length();
        let stopped_for_blocker = blocked.is_some() && self.trajectory.progress_m >= stop_at;
        let stopped_at_limit = arrived || stopped_for_blocker;
        // TODO(#53): Model realistic braking overshoot instead of stopping immediately when
        // a live route edit or sudden occupancy leaves less than one braking distance.
        let next_speed = if stopped_at_limit { 0.0 } else { next_speed };
        aircraft.ground_speed_kt = next_speed as f32;

        if !aircraft.active_ground_route.is_empty() {
            let advances = self.anchors[self.next_anchor..]
                .iter()
                .take(blocked.unwrap_or(self.anchors.len()) - self.next_anchor)
                .take_while(|anchor| anchor.distance_m <= self.trajectory.progress_m)
                .count();
            let drained = advances.min(aircraft.active_ground_route.len());
            aircraft.active_ground_route.drain(..drained);
            self.next_anchor += advances;
        }
        if next_speed == 0.0 && (stop_requested || stopped_at_limit) {
            aircraft.movement_mode = MovementMode::Holding;
            aircraft.auto_stopped_for_occupancy = stopped_for_blocker;
            if arrived {
                [aircraft.lat_deg, aircraft.lon_deg] = self.final_lat_lon;
            }
        }
        true
    }
}

fn leg_speed(from: AnchorSpeedClass, to: AnchorSpeedClass) -> f64 {
    if from == AnchorSpeedClass::Main && to == AnchorSpeedClass::Main {
        f64::from(AnchorSpeedClass::Main.speed_kt())
    } else {
        f64::from(AnchorSpeedClass::Standard.speed_kt())
    }
}

fn occupied<'a>(
    plane: LocalPlane,
    anchor: [f64; 2],
    mut others: impl Iterator<Item = &'a PhysicalAircraftState>,
) -> bool {
    others.any(|other| {
        other.movement_mode != MovementMode::Airborne
            && other.ground_speed_kt <= OCCUPIED_SPEED_KT
            && distance(anchor, plane.project(other.lat_deg, other.lon_deg)) <= OCCUPIED_RADIUS_M
    })
}

#[derive(Debug)]
struct PushbackMotion {
    plan: PushbackPlan,
    plane: LocalPlane,
    trajectory: Trajectory,
    final_lat_lon: [f64; 2],
}

impl PushbackMotion {
    fn new(aircraft: &PhysicalAircraftState, anchor: &GroundAnchor, plan: PushbackPlan) -> Self {
        let plane = LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg);
        let target = plane.project(anchor.lat_deg, anchor.lon_deg);
        let points = pushback_polyline(
            target,
            f64::from(aircraft.heading_deg),
            f64::from(plan.facing_deg % 360),
        );
        let mut trajectory = Trajectory::new(points.len());
        for point in points {
            trajectory.append_sample(point, PUSHBACK_SPEED_KT);
        }
        Self {
            plan,
            plane,
            trajectory,
            final_lat_lon: [anchor.lat_deg, anchor.lon_deg],
        }
    }

    fn matches_plan(&self, plan: &PushbackPlan) -> bool {
        self.plan
            .anchor_id
            .as_str()
            .eq_ignore_ascii_case(plan.anchor_id.as_str())
            && self.plan.facing_deg == plan.facing_deg
    }

    fn step(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        facing: f64,
        with_startup: bool,
        dt_secs: f64,
    ) {
        let remaining = self.trajectory.length() - self.trajectory.progress_m;
        let current = sanitize_speed(aircraft.ground_speed_kt).min(MAX_TOW_SPEED_KT);
        let target = PUSHBACK_SPEED_KT.min(braking_limit(
            remaining,
            0.0,
            current,
            PUSHBACK_ACCEL_KT_PER_SEC,
            dt_secs,
        ));
        let (speed, travel) = advance_speed(
            current,
            target,
            PUSHBACK_ACCEL_KT_PER_SEC,
            PUSHBACK_ACCEL_KT_PER_SEC,
            dt_secs,
        );
        aircraft.ground_speed_kt = speed as f32;

        if remaining > 0.0 && travel > 0.0 {
            self.trajectory.progress_m += travel.min(remaining);
            self.trajectory.locate(self.plane, aircraft, true);
        }
        if remaining - travel > ARRIVAL_TOLERANCE_M || speed > 0.0 {
            return;
        }

        // A plan targeting the current position only needs to finish aligning the aircraft.
        let turn = wrap_longitude(facing - f64::from(aircraft.heading_deg));
        let turn_step = PUSHBACK_TURN_DEG_PER_SEC * dt_secs;
        if self.trajectory.length() == 0.0 && turn.abs() > turn_step {
            aircraft.heading_deg = normalize_heading_f32(
                f64::from(aircraft.heading_deg) + turn.clamp(-turn_step, turn_step),
            );
            return;
        }
        [aircraft.lat_deg, aircraft.lon_deg] = self.final_lat_lon;
        aircraft.heading_deg = normalize_heading_f32(facing);
        aircraft.movement_mode = MovementMode::Holding;
        if with_startup {
            aircraft.ground_state = GroundState::Startup;
        }
        aircraft.active_pushback = None;
    }
}

fn pushback_polyline(target: [f64; 2], heading: f64, facing: f64) -> Vec<[f64; 2]> {
    let start = [0.0; 2];
    let direct_m = distance(start, target);
    if direct_m <= ARRIVAL_TOLERANCE_M {
        return vec![start];
    }

    let (east, north) = heading.to_radians().sin_cos();
    let out = [-east, -north];
    let (east, north) = facing.to_radians().sin_cos();
    let into = [-east, -north];
    let cross = |a: [f64; 2], b: [f64; 2]| a[0] * b[1] - a[1] * b[0];
    let dot = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];

    if cross(out, target).abs() <= ARRIVAL_TOLERANCE_M
        && cross(into, target).abs() <= ARRIVAL_TOLERANCE_M
        && dot(out, target) > 0.0
        && dot(into, target) > 0.0
    {
        return vec![start, target];
    }

    // Intersect the reverse ray from the stand with the required approach to the target.
    let determinant = cross(out, into);
    if determinant.abs() > 1e-6 {
        let first_leg = cross(target, into) / determinant;
        let last_leg = cross(out, target) / determinant;
        if first_leg > ARRIVAL_TOLERANCE_M
            && last_leg > ARRIVAL_TOLERANCE_M
            && first_leg + last_leg <= 2.0 * direct_m
        {
            let corner = out.map(|axis| axis * first_leg);
            return bounded_corner_fillet_polyline(&[start, corner, target]);
        }
    }

    curved_pushback_polyline(target, out, into)
}

fn curved_pushback_polyline(target: [f64; 2], out: [f64; 2], into: [f64; 2]) -> Vec<[f64; 2]> {
    use std::f64::consts::TAU;

    let radius = PUSHBACK_TURN_RADIUS_M;
    let initial = out[1].atan2(out[0]);
    let final_bearing = into[1].atan2(into[0]);
    let sweep = |from: f64, to: f64, sign: f64| {
        let turn = (sign * (to - from)).rem_euclid(TAU);
        if TAU - turn < 1e-9 {
            0.0
        } else {
            turn
        }
    };

    // Join the departure and arrival turns with a common tangent. Choose the shortest
    // valid pair of left/right turns so the aircraft leaves and arrives tail-first.
    let best = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
        .into_iter()
        .filter_map(|(first, last)| {
            let start_center = [-first * radius * out[1], first * radius * out[0]];
            let end_center = [
                target[0] - last * radius * into[1],
                target[1] + last * radius * into[0],
            ];
            let dx = end_center[0] - start_center[0];
            let dy = end_center[1] - start_center[1];
            let separation = dx.hypot(dy);
            let offset = (last - first) * radius;
            if separation < offset.abs() {
                return None;
            }
            let tangent = if separation <= ARRIVAL_TOLERANCE_M {
                initial
            } else {
                dy.atan2(dx) - (offset / separation).clamp(-1.0, 1.0).asin()
            };
            let start_sweep = sweep(initial, tangent, first);
            let end_sweep = sweep(tangent, final_bearing, last);
            let length =
                radius * (start_sweep + end_sweep) + (separation.powi(2) - offset.powi(2)).sqrt();
            Some((
                length,
                [
                    (start_center, initial, first, start_sweep),
                    (end_center, tangent, last, end_sweep),
                ],
            ))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));

    let mut points = vec![[0.0; 2]];
    if let Some((_, arcs)) = best {
        for (center, bearing, sign, arc_sweep) in arcs {
            let turn = sign * arc_sweep;
            let samples = (arc_sweep / 2_f64.to_radians()).ceil().max(1.0) as u32;
            let offset = radius * sign;
            for step in 0..=samples {
                let (sin, cos) = (bearing + turn * f64::from(step) / f64::from(samples)).sin_cos();
                points.push([center[0] + offset * sin, center[1] - offset * cos]);
            }
        }
    }
    if let Some(last) = points
        .last_mut()
        .filter(|point| distance(**point, target) <= ARRIVAL_TOLERANCE_M)
    {
        *last = target;
    } else {
        points.push(target);
    }
    points
}

// Solve for the end-of-tick speed such that this tick's travel plus the
// remaining braking distance fits before the stop or lower speed limit.
// Once a speed limit is reached, its braking envelope levels out at that speed.
fn braking_limit(distance_m: f64, limit: f64, speed: f64, decel: f64, dt_secs: f64) -> f64 {
    let distance = distance_m / METRES_PER_SECOND_PER_KNOT;
    let half_step = 0.5 * decel * dt_secs;
    ((half_step.powi(2) + limit.powi(2) + 2.0 * decel * (distance - speed * dt_secs * 0.5))
        .max(0.0)
        .sqrt()
        - half_step)
        .max(limit)
}

fn advance_speed(speed: f64, target: f64, accel: f64, decel: f64, dt_secs: f64) -> (f64, f64) {
    if !speed.is_finite() || !target.is_finite() {
        return (0.0, 0.0);
    }
    let speed = speed.max(0.0);
    let target = target.max(0.0);
    let next = target.clamp((speed - decel * dt_secs).max(0.0), speed + accel * dt_secs);
    let travel = 0.5 * (speed + next) * dt_secs * METRES_PER_SECOND_PER_KNOT;
    (next, travel)
}
