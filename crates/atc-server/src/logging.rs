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
use time::OffsetDateTime;

const LOG_CHANNEL_CAPACITY: usize = 1024;
const LOG_THREAD_NAME: &str = "atc-session-log";
const TRACING_TARGET_SESSION_LOG: &str = "session_log";

pub const SESSION_LOG_HEADER: &str = "=== ATC TRAINER SESSION LOG ===";

const TAG_INSTRUCTOR: &str = "[ I ]";
const TAG_STUDENT: &str = "[ S ]";
const TAG_SIM: &str = "[SIM]";

const KIND_POS: &str = "POS  ";
const KIND_CMD: &str = "CMD  ";
const KIND_STATE: &str = "STATE";
const KIND_TRACK: &str = "TRACK";

const NONE_LABEL: &str = "None";
const UNASSIGNED_LABEL: &str = "unassigned";

/// Source role for a session log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogActor {
    Instructor,
    Student,
    Sim,
}

impl LogActor {
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Instructor => TAG_INSTRUCTOR,
            Self::Student => TAG_STUDENT,
            Self::Sim => TAG_SIM,
        }
    }
}

/// Active student position lifecycle event logged under `POS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionEvent {
    Opened,
    Joined,
    Connected,
    Disconnected,
    Activated,
}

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
        if self.ground_state == GroundState::Flight && self.movement_mode == MovementMode::Airborne
        {
            f.write_str("Airborne")?;
            if let Some(leg) = self.pattern_leg {
                write!(f, " (Pattern {}", pattern_leg_label(leg))?;
                if let Some(maneuver) = self.pattern_maneuver {
                    write!(f, ", {}", pattern_maneuver_label(maneuver))?;
                }
                if let Some(RunwayPhaseKind::Landing(opt)) = self.runway_clearance {
                    write!(f, ", Landing {}", landing_option_label(opt))?;
                }
                return f.write_str(")");
            }
            if let Some(runway) = self.runway_clearance {
                match runway {
                    RunwayPhaseKind::Takeoff => f.write_str(" (Takeoff)")?,
                    RunwayPhaseKind::Landing(opt) => {
                        write!(f, " (Landing {})", landing_option_label(opt))?;
                    }
                }
            }
            return Ok(());
        }

        match self.movement_mode {
            MovementMode::Lineup => {
                if matches!(self.runway_clearance, Some(RunwayPhaseKind::Takeoff)) {
                    return f.write_str("Lineup (Takeoff)");
                }
                return f.write_str("Lineup");
            }
            MovementMode::TakeoffRoll => return f.write_str("Takeoff Roll"),
            MovementMode::LandingRoll => return f.write_str("Landing Roll"),
            MovementMode::Vacating => return f.write_str("Vacating"),
            _ => {}
        }

        write!(
            f,
            "{} ({})",
            ground_state_label(self.ground_state),
            movement_mode_label(self.movement_mode)
        )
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

/// Metadata written in the session header when a training session starts.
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

/// Per-session log sink. Writes human-readable flight-log lines, offloading file I/O
/// to a background thread so Tokio workers never block.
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

    pub fn write_session_started(&self, info: &SessionStartLog) {
        let now = OffsetDateTime::now_utc();
        let mut block = String::with_capacity(320);
        block.push_str(SESSION_LOG_HEADER);
        block.push('\n');
        let _ = write!(block, "Session:  {} · \"", self.session_id.as_str());
        write_sanitized(&mut block, &info.name);
        block.push_str("\"\nStarted:  ");
        write_utc_datetime(&mut block, now);
        let _ = writeln!(
            block,
            "\nAirport:  {} (Sector {}) · Active RWY {} · Traffic: {}",
            info.airport_icao.as_deref().unwrap_or(NONE_LABEL),
            info.sector_name,
            info.active_runway,
            info.aircraft_count,
        );
        let _ = write!(block, "Position: ");
        match (info.position_type, info.position_callsign.as_deref()) {
            (Some(pos_type), Some(cs)) => {
                let _ = write!(block, "{cs} ({})", position_type_label(pos_type));
            }
            (Some(pos_type), None) => {
                let _ = write!(
                    block,
                    "{} ({UNASSIGNED_LABEL})",
                    position_type_label(pos_type)
                );
            }
            (None, _) => block.push_str(UNASSIGNED_LABEL),
        }
        let _ = writeln!(block, " · Status: {}\n", session_status_label(info.status));
        self.emit_line(block);
    }

    pub fn write_position_active(
        &self,
        actor: LogActor,
        position_type: StudentPositionType,
        position_callsign: Option<&str>,
        frequency_mhz: Option<&str>,
        event: PositionEvent,
    ) {
        let mut line = self.line_prefix(actor, KIND_POS);
        let pos_label = position_type_label(position_type);
        match event {
            PositionEvent::Opened => {
                let _ = writeln!(line, "Student position opened ({pos_label})");
            }
            PositionEvent::Joined => {
                let _ = writeln!(line, "Student joined {pos_label}");
            }
            PositionEvent::Connected => {
                let target = position_callsign.unwrap_or(pos_label);
                let _ = writeln!(line, "Student connected ({target})");
            }
            PositionEvent::Disconnected => {
                let target = position_callsign.unwrap_or(pos_label);
                let _ = writeln!(line, "Student disconnected ({target})");
            }
            PositionEvent::Activated => {
                let cs = position_callsign.unwrap_or(UNASSIGNED_LABEL);
                match frequency_mhz {
                    Some(freq) => {
                        let _ = writeln!(
                            line,
                            "Active position set to {cs} ({freq} MHz, {pos_label})"
                        );
                    }
                    None => {
                        let _ = writeln!(line, "Active position set to {cs} ({pos_label})");
                    }
                }
            }
        }
        self.emit_line(line);
    }

    pub fn write_command(
        &self,
        actor: LogActor,
        callsign: Option<&str>,
        description: impl fmt::Display,
    ) {
        let mut line = self.line_prefix(actor, KIND_CMD);
        if let Some(cs) = callsign {
            let _ = write!(line, "{cs:<8} ");
        }
        let _ = write!(SanitizedWriter(&mut line), "{description}");
        line.push('\n');
        self.emit_line(line);
    }

    pub fn write_phase_change(&self, actor: LogActor, change: &PhaseChangeRecord) {
        let mut line = self.line_prefix(actor, KIND_STATE);
        let t = &change.telemetry;
        let _ = write!(
            line,
            "{:<8} Aircraft state changed: {} -> {} | ",
            change.callsign, change.from, change.to
        );
        write_telemetry_summary(&mut line, t);
        line.push('\n');
        self.emit_line(line);
    }

    pub fn write_position_track(&self, sample: &PositionTrackSample) {
        let mut line = self.line_prefix(LogActor::Sim, KIND_TRACK);
        let t = &sample.telemetry;
        let _ = write!(
            line,
            "{:<8} Position report: {} | {:.5}, {:.5} | ",
            sample.callsign, sample.phase, t.lat_deg, t.lon_deg
        );
        write_telemetry_summary(&mut line, t);
        if let Some(targets) = t.airborne_targets {
            write_targets_suffix(&mut line, targets);
        }
        line.push('\n');
        self.emit_line(line);
    }

    fn line_prefix(&self, actor: LogActor, kind: &str) -> String {
        let mut line = String::with_capacity(192);
        write_utc_time(&mut line, OffsetDateTime::now_utc());
        let _ = write!(line, " {} {kind}  ", actor.tag());
        line
    }

    fn emit_line(&self, line: String) {
        for part in line.lines() {
            if !part.is_empty() {
                tracing::info!(target: TRACING_TARGET_SESSION_LOG, "{part}");
            }
        }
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

fn write_telemetry_summary(out: &mut String, t: &AircraftTelemetry) {
    let alt = t.altitude_ft.round() as i32;
    let hdg = format_heading_deg(t.heading_deg);
    let gs = t.ground_speed_kt.round() as i32;
    let vs = t.vertical_speed_fpm.round() as i32;
    let _ = write!(out, "{alt} ft, HDG {hdg:03}°, {gs} kt");
    if vs != 0 {
        let _ = write!(out, ", {vs:+} fpm");
    }
}

fn write_targets_suffix(out: &mut String, targets: AirborneTargets) {
    if targets.heading_deg.is_none() && targets.altitude_ft.is_none() && targets.speed_kt.is_none()
    {
        return;
    }
    out.push_str(" | Targets: ");
    let mut first = true;
    if let Some(hdg) = targets.heading_deg {
        let _ = write!(out, "HDG {hdg:03}°");
        first = false;
    }
    if let Some(alt) = targets.altitude_ft {
        if !first {
            out.push_str(", ");
        }
        let _ = write!(out, "ALT {alt} ft");
        first = false;
    }
    if let Some(spd) = targets.speed_kt {
        if !first {
            out.push_str(", ");
        }
        let _ = write!(out, "SPD {spd} kt");
    }
}

fn write_utc_datetime(out: &mut String, dt: OffsetDateTime) {
    let _ = write!(
        out,
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}Z",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
    );
}

fn write_utc_time(out: &mut String, dt: OffsetDateTime) {
    let _ = write!(
        out,
        "{:02}:{:02}:{:02}Z",
        dt.hour(),
        dt.minute(),
        dt.second(),
    );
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

struct SanitizedWriter<'a>(&'a mut String);

impl fmt::Write for SanitizedWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_sanitized(self.0, s);
        Ok(())
    }
}

fn write_sanitized(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '\n' | '\r' => out.push(' '),
            other => out.push(other),
        }
    }
}

const fn ground_state_label(state: GroundState) -> &'static str {
    match state {
        GroundState::New => "New",
        GroundState::Cleared => "Cleared",
        GroundState::Pushback => "Pushback",
        GroundState::Startup => "Startup",
        GroundState::TaxiOut => "Taxi Out",
        GroundState::DepReady => "Dep Ready",
        GroundState::Arrived => "Arrived",
        GroundState::TaxiIn => "Taxi In",
        GroundState::Shutdown => "Shutdown",
        GroundState::Flight => "Flight",
    }
}

const fn movement_mode_label(mode: MovementMode) -> &'static str {
    match mode {
        MovementMode::Parked => "Parked",
        MovementMode::Pushback => "Pushback",
        MovementMode::Taxiing => "Taxiing",
        MovementMode::Holding => "Holding",
        MovementMode::Lineup => "Lineup",
        MovementMode::TakeoffRoll => "Takeoff Roll",
        MovementMode::Airborne => "Airborne",
        MovementMode::LandingRoll => "Landing Roll",
        MovementMode::Vacating => "Vacating",
    }
}

/// Human-readable label for a landing option used in session logs.
#[must_use]
pub const fn landing_option_label(option: LandingOption) -> &'static str {
    match option {
        LandingOption::FullStop => "Full Stop",
        LandingOption::StopAndGo => "Stop & Go",
        LandingOption::TouchAndGo => "Touch & Go",
        LandingOption::LowPass => "Low Pass",
    }
}

const fn pattern_leg_label(leg: PatternLeg) -> &'static str {
    match leg {
        PatternLeg::Upwind => "Upwind",
        PatternLeg::Crosswind => "Crosswind",
        PatternLeg::Downwind => "Downwind",
        PatternLeg::BaseToFinal => "Base-to-Final",
    }
}

const fn pattern_maneuver_label(maneuver: PatternManeuver) -> &'static str {
    match maneuver {
        PatternManeuver::Normal => "Normal",
        PatternManeuver::ExtendedUpwind => "Extended Upwind",
        PatternManeuver::ExtendedDownwind => "Extended Downwind",
        PatternManeuver::OrbitLeft => "Orbit Left",
        PatternManeuver::OrbitRight => "Orbit Right",
    }
}

const fn position_type_label(pos: StudentPositionType) -> &'static str {
    match pos {
        StudentPositionType::Del => "DEL",
        StudentPositionType::Gnd => "GND",
        StudentPositionType::Twr => "TWR",
    }
}

const fn session_status_label(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Draft => "Draft",
        SessionStatus::WaitingForStudent => "Waiting for student",
        SessionStatus::Running => "Running",
        SessionStatus::Paused => "Paused",
        SessionStatus::Ended => "Ended",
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
            "Airborne"
        );

        physical.runway_clearance = Some(RunwayClearance::Takeoff {
            runway: "36R".into(),
        });
        assert_eq!(
            AircraftPhase::from_physical(&physical).to_string(),
            "Airborne (Takeoff)"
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
            "Airborne (Pattern Downwind, Orbit Left, Landing Touch & Go)"
        );

        physical.traffic_pattern = None;
        physical.ground_state = GroundState::DepReady;
        physical.movement_mode = MovementMode::TakeoffRoll;
        assert_eq!(
            AircraftPhase::from_physical(&physical).to_string(),
            "Takeoff Roll"
        );
    }

    #[test]
    fn heading_zero_formats_as_360() {
        assert_eq!(format_heading_deg(0.0), 360);
        assert_eq!(format_heading_deg(359.8), 360);
        assert_eq!(format_heading_deg(5.2), 5);
    }
}
