use std::fmt::{self, Write as _};
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};

use atc_shared::aircraft::{
    AirborneTargets, LandingOption, MovementMode, PhysicalAircraftState, RunwayClearance,
};
use atc_shared::ground::GroundState;
use atc_shared::ids::{AircraftId, SessionId};
use atc_shared::pattern::{PatternLeg, PatternManeuver};
use atc_shared::role::StudentPositionType;
use atc_shared::session::SessionStatus;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

const LOG_CHANNEL_CAPACITY: usize = 1024;

pub const ACTOR_SIM: &str = "system:sim";
pub const ACTOR_STUDENT: &str = "student";

pub const POSITION_STATUS_OPEN: &str = "open";
pub const POSITION_STATUS_JOINED: &str = "joined";
pub const POSITION_STATUS_ACTIVE: &str = "active";
pub const POSITION_STATUS_CONNECTED: &str = "connected";
pub const POSITION_STATUS_DISCONNECTED: &str = "disconnected";

pub(crate) const NONE_VALUE: &str = "none";
const UNASSIGNED_VALUE: &str = "unassigned";
const LOG_THREAD_NAME: &str = "atc-session-log";
const TRACING_TARGET_SESSION_LOG: &str = "session_log";

/// Compact, copyable runway clearance summary tracked as part of [`AircraftPhase`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunwayPhaseKind {
    Takeoff,
    Landing(LandingOption),
}

/// Canonical aircraft flight/ground phase snapshot used to detect and log transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AircraftPhase {
    pub ground_state: GroundState,
    pub movement_mode: MovementMode,
    pub runway_clearance: Option<RunwayPhaseKind>,
    pub pattern_leg: Option<PatternLeg>,
    pub pattern_maneuver: Option<PatternManeuver>,
}

impl AircraftPhase {
    #[must_use]
    pub fn from_physical(physical: &PhysicalAircraftState) -> Self {
        let runway_clearance = physical.runway_clearance.as_ref().map(|clr| match clr {
            RunwayClearance::Takeoff { .. } => RunwayPhaseKind::Takeoff,
            RunwayClearance::Landing { option, .. } => RunwayPhaseKind::Landing(*option),
        });
        let (pattern_leg, pattern_maneuver) = match &physical.traffic_pattern {
            Some(pattern) => (
                Some(pattern.leg),
                (pattern.maneuver != PatternManeuver::Normal).then_some(pattern.maneuver),
            ),
            None => (None, None),
        };
        Self {
            ground_state: physical.ground_state,
            movement_mode: physical.movement_mode,
            runway_clearance,
            pattern_leg,
            pattern_maneuver,
        }
    }
}

impl fmt::Display for AircraftPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}/{}",
            ground_state_label(self.ground_state),
            movement_mode_label(self.movement_mode)
        )?;
        if let Some(leg) = self.pattern_leg {
            write!(f, "(pattern:{}", pattern_leg_label(leg))?;
            if let Some(maneuver) = self.pattern_maneuver {
                write!(f, ":{}", pattern_maneuver_label(maneuver))?;
            }
            if let Some(RunwayPhaseKind::Landing(opt)) = self.runway_clearance {
                write!(f, ",landing:{}", landing_option_label(opt))?;
            }
            return f.write_str(")");
        }
        if let Some(runway) = self.runway_clearance {
            match runway {
                RunwayPhaseKind::Takeoff => f.write_str("(takeoff)")?,
                RunwayPhaseKind::Landing(opt) => {
                    write!(f, "(landing:{})", landing_option_label(opt))?;
                }
            }
        }
        Ok(())
    }
}

/// Lightweight telemetry snapshot captured alongside phase transitions and 10-second tracks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AircraftTelemetry {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub altitude_ft: f32,
    pub heading_deg: f32,
    pub ground_speed_kt: f32,
    pub vertical_speed_fpm: f32,
    pub airborne_targets: Option<AirborneTargets>,
}

impl From<&PhysicalAircraftState> for AircraftTelemetry {
    fn from(physical: &PhysicalAircraftState) -> Self {
        Self {
            lat_deg: physical.lat_deg,
            lon_deg: physical.lon_deg,
            altitude_ft: physical.altitude_ft,
            heading_deg: physical.heading_deg,
            ground_speed_kt: physical.ground_speed_kt,
            vertical_speed_fpm: physical.vertical_speed_fpm,
            airborne_targets: physical.airborne_targets,
        }
    }
}

/// One aircraft phase transition ready to log after releasing the session lock.
#[derive(Debug, Clone)]
pub struct PhaseChangeRecord {
    pub aircraft_id: AircraftId,
    pub callsign: String,
    pub from: AircraftPhase,
    pub to: AircraftPhase,
    pub telemetry: AircraftTelemetry,
}

/// One periodic (10-second) aircraft position and state sample.
#[derive(Debug, Clone)]
pub struct PositionTrackSample {
    pub aircraft_id: AircraftId,
    pub callsign: String,
    pub phase: AircraftPhase,
    pub telemetry: AircraftTelemetry,
}

/// Metadata written when a training session starts.
#[derive(Debug, Clone)]
pub struct SessionStartLog {
    pub name: String,
    pub airport_icao: Option<String>,
    pub sector_name: String,
    pub active_runway: String,
    pub position_type: Option<StudentPositionType>,
    pub position_callsign: Option<String>,
    pub aircraft_count: usize,
    pub status: SessionStatus,
}

/// Per-session log sink. Writes one structured key=value line per event,
/// offloading file I/O to a background thread so Tokio workers never block.
pub struct SessionLog {
    session_id: SessionId,
    file_path: Option<PathBuf>,
    writer: Option<SyncSender<String>>,
}

impl SessionLog {
    pub fn new(session_id: SessionId, log_dir: Option<&Path>) -> std::io::Result<Self> {
        let (file_path, writer) = if let Some(dir) = log_dir {
            std::fs::create_dir_all(dir)?;
            let path = dir.join(session_log_filename(
                OffsetDateTime::now_utc(),
                session_id.as_str(),
            ));
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            let (tx, rx) = mpsc::sync_channel::<String>(LOG_CHANNEL_CAPACITY);
            std::thread::Builder::new()
                .name(LOG_THREAD_NAME.into())
                .spawn(move || {
                    let mut out = BufWriter::new(file);
                    while let Ok(line) = rx.recv() {
                        let _ = out.write_all(line.as_bytes());
                        while let Ok(more) = rx.try_recv() {
                            let _ = out.write_all(more.as_bytes());
                        }
                        let _ = out.flush();
                    }
                })?;
            (Some(path), Some(tx))
        } else {
            (None, None)
        };
        Ok(Self {
            session_id,
            file_path,
            writer,
        })
    }

    /// Path of the per-session log file when file logging is enabled.
    #[must_use]
    pub fn file_path(&self) -> Option<&Path> {
        self.file_path.as_deref()
    }

    pub fn write(
        &self,
        actor: &str,
        aircraft: Option<&AircraftId>,
        action: &str,
        result: impl fmt::Display,
    ) {
        let mut line = self.line_prefix(actor);
        if let Some(id) = aircraft {
            let _ = write!(line, " aircraft={}", id.as_str());
        }
        let _ = write!(line, " action={action} result=\"");
        let _ = write!(EscapedWriter(&mut line), "{result}");
        line.push_str("\"\n");
        self.emit_line(line);
    }

    pub fn write_aircraft(
        &self,
        actor: &str,
        aircraft: &AircraftId,
        callsign: &str,
        action: &str,
        result: impl fmt::Display,
    ) {
        let mut line = self.line_prefix(actor);
        let _ = write!(
            line,
            " aircraft={} callsign={callsign} action={action} result=\"",
            aircraft.as_str()
        );
        let _ = write!(EscapedWriter(&mut line), "{result}");
        line.push_str("\"\n");
        self.emit_line(line);
    }

    pub fn write_session_started(&self, actor: &str, info: &SessionStartLog) {
        let mut line = self.line_prefix(actor);
        line.push_str(" event=session_started name=\"");
        write_escaped(&mut line, &info.name);
        let _ = writeln!(
            line,
            "\" airport={} sector={} active_runway={} position_type={} position_callsign={} aircraft_count={} status={}",
            info.airport_icao.as_deref().unwrap_or(NONE_VALUE),
            info.sector_name,
            info.active_runway,
            info.position_type
                .map_or(UNASSIGNED_VALUE, position_type_label),
            info.position_callsign.as_deref().unwrap_or(UNASSIGNED_VALUE),
            info.aircraft_count,
            session_status_label(info.status),
        );
        self.emit_line(line);
    }

    pub fn write_position_active(
        &self,
        actor: &str,
        position_type: StudentPositionType,
        position_callsign: Option<&str>,
        frequency_mhz: Option<&str>,
        status: &str,
    ) {
        let mut line = self.line_prefix(actor);
        let _ = write!(
            line,
            " event=position_active position_type={} position_callsign={}",
            position_type_label(position_type),
            position_callsign.unwrap_or(UNASSIGNED_VALUE),
        );
        if let Some(freq) = frequency_mhz {
            let _ = write!(line, " frequency={freq}");
        }
        let _ = writeln!(line, " status={status}");
        self.emit_line(line);
    }

    pub fn write_phase_change(&self, actor: &str, change: &PhaseChangeRecord) {
        let mut line = self.line_prefix(actor);
        let t = &change.telemetry;
        let _ = writeln!(
            line,
            " aircraft={} callsign={} event=phase_change from={} to={} alt_ft={} hdg={:03} gs_kt={} vs_fpm={}",
            change.aircraft_id.as_str(),
            change.callsign,
            change.from,
            change.to,
            t.altitude_ft.round() as i32,
            format_heading_deg(t.heading_deg),
            t.ground_speed_kt.round() as i32,
            t.vertical_speed_fpm.round() as i32,
        );
        self.emit_line(line);
    }

    pub fn write_position_track(&self, sample: &PositionTrackSample) {
        let mut line = self.line_prefix(ACTOR_SIM);
        let t = &sample.telemetry;
        let _ = write!(
            line,
            " aircraft={} callsign={} event=position_track phase={} lat={:.5} lon={:.5} alt_ft={} hdg={:03} gs_kt={} vs_fpm={}",
            sample.aircraft_id.as_str(),
            sample.callsign,
            sample.phase,
            t.lat_deg,
            t.lon_deg,
            t.altitude_ft.round() as i32,
            format_heading_deg(t.heading_deg),
            t.ground_speed_kt.round() as i32,
            t.vertical_speed_fpm.round() as i32,
        );
        if let Some(targets) = t.airborne_targets {
            if let Some(hdg) = targets.heading_deg {
                let _ = write!(line, " tgt_hdg={hdg:03}");
            }
            if let Some(alt) = targets.altitude_ft {
                let _ = write!(line, " tgt_alt={alt}");
            }
            if let Some(spd) = targets.speed_kt {
                let _ = write!(line, " tgt_spd={spd}");
            }
        }
        line.push('\n');
        self.emit_line(line);
    }

    fn line_prefix(&self, actor: &str) -> String {
        let mut line = String::with_capacity(192);
        if let Ok(ts) = OffsetDateTime::now_utc().format(&Rfc3339) {
            line.push_str(&ts);
        }
        let _ = write!(line, " session={} actor={actor}", self.session_id.as_str());
        line
    }

    fn emit_line(&self, line: String) {
        tracing::info!(target: TRACING_TARGET_SESSION_LOG, "{}", line.trim_end());
        if let Some(tx) = &self.writer {
            if tx.try_send(line).is_err() {
                tracing::warn!(
                    session_id = self.session_id.as_str(),
                    "session log channel full or closed; dropping file log line"
                );
            }
        }
    }
}

fn session_log_filename(now: OffsetDateTime, session_id: &str) -> String {
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z_{session_id}.log",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
    )
}

fn format_heading_deg(heading_deg: f32) -> u16 {
    let rounded = heading_deg.rem_euclid(360.0).round() as u16 % 360;
    if rounded == 0 {
        360
    } else {
        rounded
    }
}

struct EscapedWriter<'a>(&'a mut String);

impl fmt::Write for EscapedWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_escaped(self.0, s);
        Ok(())
    }
}

fn write_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push(' '),
            other => out.push(other),
        }
    }
}

const fn ground_state_label(state: GroundState) -> &'static str {
    match state {
        GroundState::New => "new",
        GroundState::Cleared => "cleared",
        GroundState::Pushback => "pushback",
        GroundState::Startup => "startup",
        GroundState::TaxiOut => "taxi_out",
        GroundState::DepReady => "dep_ready",
        GroundState::Arrived => "arrived",
        GroundState::TaxiIn => "taxi_in",
        GroundState::Shutdown => "shutdown",
        GroundState::Flight => "flight",
    }
}

const fn movement_mode_label(mode: MovementMode) -> &'static str {
    match mode {
        MovementMode::Parked => "parked",
        MovementMode::Pushback => "pushback",
        MovementMode::Taxiing => "taxiing",
        MovementMode::Holding => "holding",
        MovementMode::Lineup => "lineup",
        MovementMode::TakeoffRoll => "takeoff_roll",
        MovementMode::Airborne => "airborne",
        MovementMode::LandingRoll => "landing_roll",
        MovementMode::Vacating => "vacating",
    }
}

const fn landing_option_label(option: LandingOption) -> &'static str {
    match option {
        LandingOption::FullStop => "full_stop",
        LandingOption::StopAndGo => "stop_and_go",
        LandingOption::TouchAndGo => "touch_and_go",
        LandingOption::LowPass => "low_pass",
    }
}

const fn pattern_leg_label(leg: PatternLeg) -> &'static str {
    match leg {
        PatternLeg::Upwind => "upwind",
        PatternLeg::Crosswind => "crosswind",
        PatternLeg::Downwind => "downwind",
        PatternLeg::BaseToFinal => "base_to_final",
    }
}

const fn pattern_maneuver_label(maneuver: PatternManeuver) -> &'static str {
    match maneuver {
        PatternManeuver::Normal => "normal",
        PatternManeuver::ExtendedUpwind => "extended_upwind",
        PatternManeuver::ExtendedDownwind => "extended_downwind",
        PatternManeuver::OrbitLeft => "orbit_left",
        PatternManeuver::OrbitRight => "orbit_right",
    }
}

const fn position_type_label(pos: StudentPositionType) -> &'static str {
    match pos {
        StudentPositionType::Del => "del",
        StudentPositionType::Gnd => "gnd",
        StudentPositionType::Twr => "twr",
    }
}

const fn session_status_label(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Draft => "draft",
        SessionStatus::WaitingForStudent => "waiting_for_student",
        SessionStatus::Running => "running",
        SessionStatus::Paused => "paused",
        SessionStatus::Ended => "ended",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use atc_shared::aircraft::SquawkMode;
    use atc_shared::pattern::{PatternDirection, TrafficPatternState};

    fn sample_physical() -> PhysicalAircraftState {
        PhysicalAircraftState {
            lat_deg: 50.345,
            lon_deg: 30.89472,
            heading_deg: 0.0,
            altitude_ft: 1500.0,
            ground_speed_kt: 95.0,
            air_speed_kt: Some(95.0),
            vertical_speed_fpm: 0.0,
            movement_mode: MovementMode::Airborne,
            squawk_mode: SquawkMode::Charlie,
            squawk_code: Some("7000".into()),
            stand_label: None,
            ground_state: GroundState::Flight,
            active_ground_route: Vec::new(),
            draft_ground_route: Vec::new(),
            active_pushback: None,
            active_ground_leg_speed_kt: None,
            auto_stopped_for_occupancy: false,
            runway_clearance: None,
            traffic_pattern: None,
            airborne_targets: None,
        }
    }

    #[test]
    fn aircraft_phase_formats_ground_runway_and_pattern_states() {
        let mut physical = sample_physical();
        assert_eq!(
            AircraftPhase::from_physical(&physical).to_string(),
            "flight/airborne"
        );

        physical.runway_clearance = Some(RunwayClearance::Takeoff {
            runway: "36R".into(),
        });
        assert_eq!(
            AircraftPhase::from_physical(&physical).to_string(),
            "flight/airborne(takeoff)"
        );

        physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36L".into(),
            option: LandingOption::TouchAndGo,
        });
        physical.traffic_pattern = Some(TrafficPatternState {
            runway: "36L".into(),
            direction: PatternDirection::Left,
            leg: PatternLeg::Downwind,
            maneuver: PatternManeuver::OrbitLeft,
            joining_via: None,
            overhead_joining: false,
        });
        assert_eq!(
            AircraftPhase::from_physical(&physical).to_string(),
            "flight/airborne(pattern:downwind:orbit_left,landing:touch_and_go)"
        );
    }

    #[test]
    fn heading_zero_formats_as_360() {
        assert_eq!(format_heading_deg(0.0), 360);
        assert_eq!(format_heading_deg(359.8), 360);
        assert_eq!(format_heading_deg(5.2), 5);
    }
}
