use std::fmt::{self, Write as _};
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};

use atc_shared::aircraft::AirborneTargets;
use atc_shared::ids::{AircraftId, AtcCallsign, SessionId};
use atc_shared::role::StudentPositionType;
use atc_shared::session::{SessionStatus, StudentPosition};
use time::OffsetDateTime;

use crate::phase::{AircraftPhase, AircraftTelemetry};

const LOG_CHANNEL_CAPACITY: usize = 1024;
const LOG_THREAD_NAME: &str = "atc-session-log";
const TRACING_TARGET_SESSION_LOG: &str = "session_log";

const SESSION_LOG_HEADER: &str = "=== ATC TRAINER SESSION LOG ===";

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
        position: &StudentPosition,
        event: PositionEvent,
    ) {
        let mut line = self.line_prefix(actor, KIND_POS);
        let pos_label = position_type_label(position.position_type);
        let position_callsign = position
            .position_callsign
            .as_ref()
            .map(AtcCallsign::as_str);
        let frequency_mhz = position.frequency_mhz.as_deref();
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
    atc_shared::aircraft::aviation_heading(f64::from(heading_deg))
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
