use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use atc_shared::aircraft::AircraftState;
use atc_shared::ground::{AnchorCapability, GroundAnchor};
use atc_shared::ids::{AircraftId, ConnectionId, SectorId, SessionHash, SessionId, TrainerId};
use atc_shared::protocol::{HelloPayload, ServerEvent, SessionUpdatedPayload};
use atc_shared::role::Role;
use atc_shared::scenario::{ResolvedScenario, ScenarioFile};
use atc_shared::sector::{SectorIdentity, BUILTIN_SECTOR_ID, BUILTIN_SECTOR_NAME};
use atc_shared::session::{
    ConnectionState, SessionState, SessionStatus, SessionSummary, StudentPosition, TrainerInfo,
};
use atc_shared::validation::{is_valid_coordinates, is_valid_squawk};
use rand::distr::{Alphanumeric, SampleString};
use time::OffsetDateTime;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use crate::config::ServerConfig;
use crate::error::AppError;
use crate::logging::SessionLog;
use crate::scenario::resolve_standalone_scenario;
use crate::sim::{spawn_session_loop, AircraftMotion};

/// Capacity for per-session broadcast channels (v1 = 2 trainers + 1 student).
const BROADCAST_CAPACITY: usize = 64;

pub struct SessionRecord {
    pub anchors: Vec<GroundAnchor>,
    pub motions: HashMap<AircraftId, AircraftMotion>,
    pub session_id: SessionId,
    pub session_hash: SessionHash,
    pub name: String,
    pub status: SessionStatus,
    pub sector_id: SectorId,
    pub sector_name: String,
    pub airport_icao: Option<String>,
    pub student_position: Option<StudentPosition>,
    pub trainers: Vec<TrainerInfo>,
    pub aircraft: Vec<AircraftState>,
    pub active_runway: String,
    pub metar: String,
    pub revision: u64,
    pub broadcaster: broadcast::Sender<Arc<ServerEvent>>,
    pub log: Arc<SessionLog>,
    pub(crate) sim_task: Option<JoinHandle<()>>,
    pub(crate) events: SessionEvents,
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
            student_position: self.student_position.clone(),
            trainers: self.trainers.clone(),
            aircraft: self.aircraft.clone(),
            active_runway: self.active_runway.clone(),
            metar: self.metar.clone(),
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
        self.revision = self.revision.saturating_add(1);
        let payload = SessionUpdatedPayload {
            status,
            active_runway,
            revision: self.revision,
        };
        self.events
            .pending
            .push_back(Arc::new(ServerEvent::SessionUpdated(payload)));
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
        self.create_seeded(cfg, name, lead_trainer_id, sector, None, Vec::new())
    }

    /// Create an in-app session, optionally seeded by a scenario resolved against its local sector.
    pub fn create_with_scenario(
        &self,
        cfg: &ServerConfig,
        name: String,
        lead_trainer_id: TrainerId,
        sector: SectorIdentity,
        scenario: Option<ResolvedScenario>,
        anchors: Vec<GroundAnchor>,
    ) -> Result<Arc<Mutex<SessionRecord>>, AppError> {
        let seed = scenario.map(|scenario| SessionSeed {
            airport_icao: Some(scenario.airport_icao),
            aircraft: scenario.aircraft,
            active_runway: scenario.initial_active_runway,
            metar: scenario.metar,
        });
        self.create_seeded(cfg, name, lead_trainer_id, Some(sector), seed, anchors)
    }

    pub(crate) fn create_seeded(
        &self,
        cfg: &ServerConfig,
        name: String,
        lead_trainer_id: TrainerId,
        sector: Option<SectorIdentity>,
        seed: Option<SessionSeed>,
        anchors: Vec<GroundAnchor>,
    ) -> Result<Arc<Mutex<SessionRecord>>, AppError> {
        validate_catalog(&anchors)?;
        let seed = resolve_seed(cfg, seed)?;
        let SessionSeed {
            airport_icao,
            mut aircraft,
            active_runway,
            metar,
        } = seed.unwrap_or_else(|| SessionSeed {
            airport_icao: None,
            aircraft: Vec::new(),
            active_runway: "18".into(),
            metar: String::new(),
        });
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
        let log = SessionLog::new(session_id.clone(), cfg.log_dir.as_deref())
            .map_err(|e| AppError::Internal(format!("log init: {e}")))?;

        let (sector_id, sector_name) = match sector {
            Some(identity) => (identity.sector_id, identity.name),
            None => (
                SectorId::new(BUILTIN_SECTOR_ID),
                BUILTIN_SECTOR_NAME.to_owned(),
            ),
        };

        let record = SessionRecord {
            anchors,
            motions,
            session_id: session_id.clone(),
            session_hash: session_hash.clone(),
            name,
            status: SessionStatus::Draft,
            sector_id,
            sector_name,
            airport_icao,
            student_position: None,
            trainers: vec![TrainerInfo {
                trainer_id: lead_trainer_id,
                connected: true,
            }],
            aircraft,
            active_runway,
            metar,
            revision: 1,
            broadcaster,
            log: Arc::new(log),
            sim_task: None,
            events: SessionEvents::default(),
        };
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

fn validate_catalog(anchors: &[GroundAnchor]) -> Result<(), AppError> {
    let mut ids = HashSet::with_capacity(anchors.len());
    let mut headings = HashSet::new();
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
        headings.clear();
        for capability in &anchor.capabilities {
            if matches!(capability, AnchorCapability::PushbackFacing(heading) if *heading >= 360 || !headings.insert(*heading))
            {
                return Err(AppError::BadRequest(format!(
                    "Invalid or duplicate pushback heading on anchor {id}"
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
