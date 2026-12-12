use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use atc_shared::aircraft::AircraftState;
use atc_shared::ground::{AnchorCapability, GroundAnchor};
use atc_shared::ids::{
    AircraftId, AtcCallsign, ConnectionId, SectorId, SessionHash, SessionId, TrainerId,
};
use atc_shared::pattern::{
    normalize_runway_designator, TrafficPatternDefinition, VfrReportingPoint,
};
use atc_shared::protocol::{HelloPayload, ServerEvent, SessionUpdatedPayload};
use atc_shared::role::Role;
use atc_shared::scenario::{ResolvedScenario, ScenarioFile};
use atc_shared::sector::{SectorIdentity, BUILTIN_SECTOR_ID, BUILTIN_SECTOR_NAME};
use atc_shared::session::{
    fallback_atc_positions, AtcPosition, ConnectionState, SessionCatalog, SessionState,
    SessionStatus, SessionSummary, StudentPosition, TrainerInfo, DEFAULT_TRANSITION_ALTITUDE_FT,
};
use atc_shared::validation::{
    is_valid_atc_callsign, is_valid_atc_frequency, is_valid_coordinates, is_valid_squawk,
};
use rand::distr::{Alphanumeric, SampleString};
use time::OffsetDateTime;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::config::ServerConfig;
use crate::error::AppError;
use crate::logging::{SessionLog, SessionStartLog, NONE_VALUE};
use crate::scenario::resolve_standalone_scenario;
use crate::sim::{spawn_session_loop, AircraftMotion};

/// Capacity for per-session broadcast channels (v1 = 2 trainers + 1 student).
const BROADCAST_CAPACITY: usize = 64;

pub struct SessionRecord {
    pub anchors: Vec<GroundAnchor>,
    pub traffic_patterns: Vec<TrafficPatternDefinition>,
    pub vfr_points: Vec<VfrReportingPoint>,
    pub motions: HashMap<AircraftId, AircraftMotion>,
    pub session_id: SessionId,
    pub session_hash: SessionHash,
    pub name: String,
    pub status: SessionStatus,
    pub sector_id: SectorId,
    pub sector_name: String,
    pub airport_icao: Option<String>,
    pub atc_positions: Vec<AtcPosition>,
    pub emulated_neighbors: Vec<AtcCallsign>,
    pub student_position: Option<StudentPosition>,
    pub trainers: Vec<TrainerInfo>,
    pub aircraft: Vec<AircraftState>,
    pub active_runway: String,
    pub metar: String,
    pub transition_altitude_ft: i32,
    pub revision: u64,
    pub broadcaster: broadcast::Sender<Arc<ServerEvent>>,
    pub log: Arc<SessionLog>,
    pub(crate) sim_task: Option<JoinHandle<()>>,
    pub(crate) events: SessionEvents,
    pub(crate) position_track_elapsed_secs: f64,
}

#[derive(Default)]
pub(crate) struct SessionEvents {
    pub(crate) pending: VecDeque<Arc<ServerEvent>>,
    publishing: bool,
}

impl Drop for SessionRecord {
    fn drop(&mut self) {
        if let Some(task) = self.sim_task.take() {
            task.abort();
        }
    }
}

impl SessionRecord {
    pub(crate) fn ensure_sim_task(&mut self, arc: &Arc<Mutex<Self>>) {
        if self.sim_task.is_none() && self.status != SessionStatus::Ended {
            self.sim_task = spawn_session_loop(Arc::downgrade(arc));
        }
    }

    /// Take ownership of the background 1 Hz simulation task handle (e.g. to await clean
    /// termination after setting [`SessionStatus::Ended`]).
    #[must_use]
    pub fn take_sim_task(&mut self) -> Option<JoinHandle<()>> {
        self.sim_task.take()
    }

    /// Snapshot of session metadata for `event=session_started` log lines.
    #[must_use]
    pub fn session_start_log(&self) -> SessionStartLog {
        SessionStartLog {
            name: self.name.clone(),
            airport_icao: self.airport_icao.clone(),
            sector_name: self.sector_name.clone(),
            active_runway: self.active_runway.clone(),
            position_type: self.student_position.as_ref().map(|p| p.position_type),
            position_callsign: self
                .student_position
                .as_ref()
                .and_then(|p| p.position_callsign.as_ref())
                .map(|c| c.as_str().to_owned()),
            aircraft_count: self.aircraft.len(),
            status: self.status,
        }
    }

    #[must_use]
    pub fn to_state(&self) -> SessionState {
        SessionState {
            session_id: self.session_id.clone(),
            name: self.name.clone(),
            session_hash: self.session_hash.clone(),
            status: self.status,
            sector_id: self.sector_id.clone(),
            sector_name: self.sector_name.clone(),
            airport_icao: self.airport_icao.clone(),
            atc_positions: self.atc_positions.clone(),
            traffic_patterns: self.traffic_patterns.clone(),
            vfr_points: self.vfr_points.clone(),
            emulated_neighbors: self.emulated_neighbors.clone(),
            student_position: self.student_position.clone(),
            trainers: self.trainers.clone(),
            aircraft: self.aircraft.clone(),
            active_runway: self.active_runway.clone(),
            metar: self.metar.clone(),
            transition_altitude_ft: self.transition_altitude_ft,
            server_time: OffsetDateTime::now_utc(),
            revision: self.revision,
        }
    }

    /// Bump the revision and queue a `SessionUpdated` event for publication.
    pub(crate) fn queue_session_update(
        &mut self,
        status: Option<SessionStatus>,
        active_runway: Option<String>,
    ) -> u64 {
        if let Some(s) = status {
            self.status = s;
        }
        if let Some(r) = &active_runway {
            self.active_runway.clone_from(r);
        }
        self.push_session_updated(status, active_runway, None, None)
    }

    /// Bump the revision and queue already-applied incremental session deltas for publication.
    pub(crate) fn queue_session_delta(
        &mut self,
        student_position: Option<StudentPosition>,
        emulated_neighbors: Option<Vec<AtcCallsign>>,
    ) -> u64 {
        self.push_session_updated(None, None, student_position, emulated_neighbors)
    }

    fn push_session_updated(
        &mut self,
        status: Option<SessionStatus>,
        active_runway: Option<String>,
        student_position: Option<StudentPosition>,
        emulated_neighbors: Option<Vec<AtcCallsign>>,
    ) -> u64 {
        self.revision = self.revision.saturating_add(1);
        let payload = SessionUpdatedPayload {
            status,
            active_runway,
            student_position,
            emulated_neighbors,
            revision: self.revision,
        };
        self.events
            .pending
            .push_back(Arc::new(ServerEvent::SessionUpdated(Box::new(payload))));
        self.revision
    }

    #[must_use]
    pub fn to_summary(&self) -> SessionSummary {
        SessionSummary {
            session_id: self.session_id.clone(),
            name: self.name.clone(),
            session_hash: self.session_hash.clone(),
            status: self.status,
            student_position_type: self.student_position.as_ref().map(|p| p.position_type),
            student_connected: self
                .student_position
                .as_ref()
                .is_some_and(|p| p.connection_state == ConnectionState::Connected),
            connected_trainers: self.trainers.iter().filter(|t| t.connected).count(),
        }
    }
}

pub(crate) fn lock_session(
    arc: &Mutex<SessionRecord>,
) -> Result<MutexGuard<'_, SessionRecord>, AppError> {
    arc.lock()
        .map_err(|_| AppError::Internal("session state poisoned".into()))
}

pub(crate) fn publish_session_events(arc: &Mutex<SessionRecord>) -> Result<(), AppError> {
    let mut rec = lock_session(arc)?;
    if rec.events.publishing || rec.events.pending.is_empty() {
        return Ok(());
    }
    // One publisher preserves mutation order while releasing the state lock for each send.
    rec.events.publishing = true;
    let broadcaster = rec.broadcaster.clone();
    while let Some(event) = rec.events.pending.pop_front() {
        drop(rec);
        let _ = broadcaster.send(event);
        rec = lock_session(arc)?;
    }
    rec.events.publishing = false;
    Ok(())
}

/// Publish a session update after applying it to the authoritative state.
pub fn update_session(
    arc: &Mutex<SessionRecord>,
    status: Option<SessionStatus>,
    active_runway: Option<String>,
) -> Result<u64, AppError> {
    let revision = lock_session(arc)?.queue_session_update(status, active_runway);
    publish_session_events(arc)?;
    Ok(revision)
}

pub(crate) struct SessionSeed {
    pub airport_icao: Option<String>,
    pub aircraft: Vec<AircraftState>,
    pub active_runway: String,
    pub metar: String,
    pub transition_altitude_ft: i32,
}

#[derive(Default)]
struct RegistryInner {
    by_id: HashMap<SessionId, Arc<Mutex<SessionRecord>>>,
    by_hash: HashMap<SessionHash, Arc<Mutex<SessionRecord>>>,
}

#[derive(Default)]
pub struct SessionRegistry {
    inner: RwLock<RegistryInner>,
}

impl SessionRegistry {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn create(
        &self,
        cfg: &ServerConfig,
        name: String,
        lead_trainer_id: TrainerId,
        sector: Option<SectorIdentity>,
    ) -> Result<Arc<Mutex<SessionRecord>>, AppError> {
        self.create_seeded(
            cfg,
            name,
            lead_trainer_id,
            sector,
            None,
            SessionCatalog::default(),
        )
    }

    /// Create an in-app session, optionally seeded by a scenario resolved against its local sector.
    pub fn create_with_scenario(
        &self,
        cfg: &ServerConfig,
        name: String,
        lead_trainer_id: TrainerId,
        sector: SectorIdentity,
        scenario: Option<ResolvedScenario>,
        catalog: SessionCatalog,
    ) -> Result<Arc<Mutex<SessionRecord>>, AppError> {
        let seed = scenario.map(|scenario| SessionSeed {
            airport_icao: Some(scenario.airport_icao),
            aircraft: scenario.aircraft,
            active_runway: scenario.initial_active_runway,
            metar: scenario.metar,
            transition_altitude_ft: scenario.transition_altitude_ft,
        });
        self.create_seeded(cfg, name, lead_trainer_id, Some(sector), seed, catalog)
    }

    pub(crate) fn create_seeded(
        &self,
        cfg: &ServerConfig,
        name: String,
        lead_trainer_id: TrainerId,
        sector: Option<SectorIdentity>,
        seed: Option<SessionSeed>,
        catalog: SessionCatalog,
    ) -> Result<Arc<Mutex<SessionRecord>>, AppError> {
        let SessionCatalog {
            anchors,
            atc_positions,
            traffic_patterns,
            vfr_points,
        } = catalog;
        validate_catalog(&anchors)?;
        let traffic_patterns = normalize_traffic_patterns(traffic_patterns)?;
        let vfr_points = normalize_vfr_points(vfr_points)?;
        let mut atc_positions = normalize_atc_positions(atc_positions)?;
        let seed = resolve_seed(cfg, seed)?;
        let SessionSeed {
            airport_icao,
            mut aircraft,
            active_runway,
            metar,
            transition_altitude_ft,
        } = seed.unwrap_or_else(|| SessionSeed {
            airport_icao: None,
            aircraft: Vec::new(),
            active_runway: "18".into(),
            metar: String::new(),
            transition_altitude_ft: DEFAULT_TRANSITION_ALTITUDE_FT,
        });
        if atc_positions.is_empty() {
            if let Some(icao) = airport_icao.as_deref() {
                atc_positions = fallback_atc_positions(icao);
            }
        }
        let mut motions = HashMap::new();
        for entry in &mut aircraft {
            let physical = &mut entry.physical;
            if !physical.active_ground_route.is_empty() {
                let route =
                    crate::commands::ground::taxi_route(&anchors, &physical.active_ground_route)?;
                let mut motion = AircraftMotion::default();
                motion.replace_route(physical, &route, &anchors);
                motions.insert(entry.aircraft_id.clone(), motion);
            }
            entry.physical.heading_deg = entry.physical.heading_deg.rem_euclid(360.0);
            entry.active_path = None;
            entry.revision = 1;
        }

        let session_id = SessionId::new(prefixed_id("sess_", 8));
        let session_hash = SessionHash::new(prefixed_upper_id("join-", 6));

        let (broadcaster, _) = broadcast::channel(BROADCAST_CAPACITY);
        let log = Arc::new(
            SessionLog::new(session_id.clone(), cfg.log_dir.as_deref())
                .map_err(|e| AppError::Internal(format!("log init: {e}")))?,
        );

        let (sector_id, sector_name) = match sector {
            Some(identity) => (identity.sector_id, identity.name),
            None => (
                SectorId::new(BUILTIN_SECTOR_ID),
                BUILTIN_SECTOR_NAME.to_owned(),
            ),
        };

        let actor_label = lead_trainer_id.as_str().to_owned();
        let record = SessionRecord {
            anchors,
            traffic_patterns,
            vfr_points,
            motions,
            session_id: session_id.clone(),
            session_hash: session_hash.clone(),
            name,
            status: SessionStatus::Draft,
            sector_id,
            sector_name,
            airport_icao,
            atc_positions,
            emulated_neighbors: Vec::new(),
            student_position: None,
            trainers: vec![TrainerInfo {
                trainer_id: lead_trainer_id,
                connected: true,
            }],
            aircraft,
            active_runway,
            metar,
            transition_altitude_ft,
            revision: 1,
            broadcaster,
            log: Arc::clone(&log),
            sim_task: None,
            events: SessionEvents::default(),
            position_track_elapsed_secs: 0.0,
        };
        log.write(
            &actor_label,
            None,
            "session_created",
            format_args!(
                "name={} airport={} sector={} active_runway={} aircraft_count={}",
                record.name,
                record.airport_icao.as_deref().unwrap_or(NONE_VALUE),
                record.sector_name,
                record.active_runway,
                record.aircraft.len(),
            ),
        );
        let arc = Arc::new(Mutex::new(record));
        lock_session(&arc)?.ensure_sim_task(&arc);
        let mut inner = self
            .inner
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        inner.by_id.insert(session_id, Arc::clone(&arc));
        inner.by_hash.insert(session_hash, Arc::clone(&arc));
        drop(inner);
        Ok(arc)
    }

    #[must_use]
    pub fn get<Q>(&self, id: &Q) -> Option<Arc<Mutex<SessionRecord>>>
    where
        SessionId: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .by_id
            .get(id)
            .cloned()
    }

    #[must_use]
    pub fn find_by_hash<Q>(&self, hash: &Q) -> Option<Arc<Mutex<SessionRecord>>>
    where
        SessionHash: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .by_hash
            .get(hash)
            .cloned()
    }
}

fn normalize_atc_positions(positions: Vec<AtcPosition>) -> Result<Vec<AtcPosition>, AppError> {
    let mut out: Vec<AtcPosition> = Vec::with_capacity(positions.len());
    for pos in positions {
        let callsign = pos.callsign.as_str().trim();
        let frequency = pos.frequency_mhz.trim();
        if !is_valid_atc_callsign(callsign) || !is_valid_atc_frequency(frequency) {
            return Err(AppError::BadRequest(format!(
                "Invalid ATC position ({:?}, {:?})",
                pos.callsign, pos.frequency_mhz
            )));
        }
        if !out
            .iter()
            .any(|existing| existing.callsign.as_str().eq_ignore_ascii_case(callsign))
        {
            out.push(AtcPosition {
                callsign: AtcCallsign::new(callsign.to_ascii_uppercase()),
                frequency_mhz: frequency.to_owned(),
            });
        }
    }
    Ok(out)
}

fn validate_catalog(anchors: &[GroundAnchor]) -> Result<(), AppError> {
    let mut ids = HashSet::with_capacity(anchors.len());
    let mut seen_capabilities = HashSet::new();
    for anchor in anchors {
        let id = anchor.id.as_str();
        if id.is_empty()
            || id.trim() != id
            || id.chars().any(char::is_control)
            || !ids.insert(id.to_ascii_uppercase())
        {
            return Err(AppError::BadRequest(format!(
                "Invalid or duplicate ground anchor ID {id:?}"
            )));
        }
        if !is_valid_coordinates(anchor.lat_deg, anchor.lon_deg) || anchor.capabilities.is_empty() {
            return Err(AppError::BadRequest(format!(
                "Invalid position or missing capabilities for anchor {id}"
            )));
        }
        seen_capabilities.clear();
        for &capability in &anchor.capabilities {
            if matches!(capability, AnchorCapability::PushbackFacing(heading) if heading >= 360) {
                return Err(AppError::BadRequest(format!(
                    "Invalid pushback heading on anchor {id}"
                )));
            }
            if !seen_capabilities.insert(capability) {
                return Err(AppError::BadRequest(format!(
                    "Duplicate capability {capability:?} on anchor {id}"
                )));
            }
        }
    }
    Ok(())
}

fn resolve_seed(
    cfg: &ServerConfig,
    seed: Option<SessionSeed>,
) -> Result<Option<SessionSeed>, AppError> {
    match seed {
        Some(seed) => {
            // HTTP callers can supply resolved state without going through the TOML resolver.
            let mut ids = HashSet::with_capacity(seed.aircraft.len());
            for aircraft in &seed.aircraft {
                let id = aircraft.aircraft_id.as_str();
                if id.trim().is_empty() || !ids.insert(id) {
                    return Err(AppError::BadRequest(format!(
                        "invalid or duplicate aircraft_id {id:?}"
                    )));
                }
                let physical = &aircraft.physical;
                if !is_valid_coordinates(physical.lat_deg, physical.lon_deg)
                    || !(0.0..=360.0).contains(&physical.heading_deg)
                {
                    return Err(AppError::BadRequest(format!(
                        "invalid position or heading for aircraft {id:?}"
                    )));
                }
                if [
                    physical.squawk_code.as_deref(),
                    aircraft.student.assigned_squawk.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|code| !is_valid_squawk(code))
                {
                    return Err(AppError::BadRequest(format!(
                        "invalid squawk for aircraft {id:?}"
                    )));
                }
                if aircraft.student.pending_transfer.is_some() {
                    return Err(AppError::BadRequest(format!(
                        "initial aircraft {id:?} must not have a pending_transfer"
                    )));
                }
            }
            Ok(Some(seed))
        }
        None => cfg
            .builtin_scenario_toml
            .as_deref()
            .map(|toml| {
                let scenario = ScenarioFile::from_toml_str(toml)
                    .map_err(|e| AppError::Internal(format!("scenario parse: {e}")))?;
                let resolved = resolve_standalone_scenario(&scenario)
                    .map_err(|e| AppError::Internal(format!("scenario validation: {e}")))?;
                Ok(SessionSeed {
                    airport_icao: Some(resolved.airport_icao),
                    aircraft: resolved.aircraft,
                    active_runway: resolved.initial_active_runway,
                    metar: resolved.metar,
                    transition_altitude_ft: resolved.transition_altitude_ft,
                })
            })
            .transpose(),
    }
}

#[must_use]
pub fn rand_suffix(n: usize) -> String {
    let mut rng = rand::rng();
    Alphanumeric.sample_string(&mut rng, n)
}

#[must_use]
pub fn prefixed_id(prefix: &str, random_len: usize) -> String {
    let mut out = String::with_capacity(prefix.len() + random_len);
    out.push_str(prefix);
    let mut rng = rand::rng();
    Alphanumeric.append_string(&mut rng, &mut out, random_len);
    out
}

#[must_use]
pub fn prefixed_upper_id(prefix: &str, random_len: usize) -> String {
    let mut out = prefixed_id(prefix, random_len);
    out[prefix.len()..].make_ascii_uppercase();
    out
}

#[must_use]
pub fn initial_hello(role: Role, connection_id: ConnectionId) -> ServerEvent {
    ServerEvent::Hello(HelloPayload {
        connection_id,
        role,
    })
}

fn normalize_traffic_patterns(
    patterns: Vec<TrafficPatternDefinition>,
) -> Result<Vec<TrafficPatternDefinition>, AppError> {
    let mut seen = HashSet::with_capacity(patterns.len());
    let mut normalized = Vec::with_capacity(patterns.len());
    for pattern in patterns {
        let Some(runway) = normalize_runway_designator(&pattern.runway) else {
            return Err(AppError::BadRequest(format!(
                "invalid traffic pattern runway {:?}",
                pattern.runway
            )));
        };
        if !seen.insert(runway.clone()) {
            return Err(AppError::BadRequest(format!(
                "duplicate traffic pattern for runway {runway}"
            )));
        }
        if !pattern.pattern_altitude_ft.is_finite()
            || !(500.0..=10_000.0).contains(&pattern.pattern_altitude_ft)
            || !pattern.downwind_offset_nm.is_finite()
            || pattern.downwind_offset_nm < 0.5
            || !pattern.upwind_extension_nm.is_finite()
            || pattern.upwind_extension_nm < 0.2
            || !pattern.base_extension_nm.is_finite()
            || pattern.base_extension_nm < 0.5
        {
            return Err(AppError::BadRequest(format!(
                "invalid traffic pattern dimensions for runway {runway}"
            )));
        }
        normalized.push(TrafficPatternDefinition {
            runway,
            direction: pattern.direction,
            pattern_altitude_ft: pattern.pattern_altitude_ft,
            downwind_offset_nm: pattern.downwind_offset_nm,
            upwind_extension_nm: pattern.upwind_extension_nm,
            base_extension_nm: pattern.base_extension_nm,
        });
    }
    Ok(normalized)
}

fn normalize_vfr_points(
    points: Vec<VfrReportingPoint>,
) -> Result<Vec<VfrReportingPoint>, AppError> {
    let mut seen = HashSet::with_capacity(points.len());
    let mut normalized = Vec::with_capacity(points.len());
    for point in points {
        let name = point.name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(AppError::BadRequest(
                "VFR reporting point name must not be empty".into(),
            ));
        }
        if !is_valid_coordinates(point.lat_deg, point.lon_deg) {
            return Err(AppError::BadRequest(format!(
                "invalid coordinates for VFR reporting point {name:?}"
            )));
        }
        if !seen.insert(name.to_ascii_uppercase()) {
            return Err(AppError::BadRequest(format!(
                "duplicate VFR reporting point {name:?}"
            )));
        }
        normalized.push(VfrReportingPoint {
            name: name.to_owned(),
            lat_deg: point.lat_deg,
            lon_deg: point.lon_deg,
            altitude_ft: point.altitude_ft,
        });
    }
    Ok(normalized)
}
