use atc_shared::{
    protocol::{JoinStudentResponse, ServerEvent},
    sector::SectorIdentity,
    session::SessionState,
};
use gpui::SharedString;

/// Convert an `http://` or `https://` base URL into the matching `ws://` or `wss://` base URL.
///
/// # Errors
///
/// Returns an error when the URL lacks an HTTP(S) scheme or host.
pub fn ws_base_from_http(http_base: &str) -> Result<String, &'static str> {
    let trimmed = http_base.trim().trim_end_matches('/');
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or("server address must start with http:// or https://")?;
    let ws_scheme = if scheme.eq_ignore_ascii_case("http") {
        "ws://"
    } else if scheme.eq_ignore_ascii_case("https") {
        "wss://"
    } else {
        return Err("server address must start with http:// or https://");
    };
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || host.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err("server address must include a host");
    }
    let mut ws = String::with_capacity(ws_scheme.len() + rest.len());
    ws.push_str(ws_scheme);
    ws.push_str(rest);
    Ok(ws)
}

/// Cached, locally-mutated mirror of the server's `SessionState`.
///
/// `apply_event` is the pure reducer used both by tests and by the runtime
/// when forwarding `ServerEvent`s from the WebSocket task.
#[derive(Debug, Clone)]
pub struct CachedSession {
    pub state: SessionState,
}

impl CachedSession {
    #[must_use]
    pub const fn from_snapshot(state: SessionState) -> Self {
        Self { state }
    }

    /// Apply a server event to the cached state. Returns true when state
    /// was meaningfully updated.
    pub fn apply_event(&mut self, event: &ServerEvent) -> bool {
        match event {
            ServerEvent::Hello(_)
            | ServerEvent::CommandRejected(_)
            | ServerEvent::SystemNotice(_) => false,
            ServerEvent::SessionState(snap) => {
                self.state.clone_from(snap);
                true
            }
            ServerEvent::SessionUpdated(p) => {
                if let Some(s) = p.status {
                    self.state.status = s;
                }
                if let Some(rwy) = &p.active_runway {
                    self.state.active_runway.clone_from(rwy);
                }
                if let Some(pos) = &p.student_position {
                    if let Some(existing) = &mut self.state.student_position {
                        existing.clone_from(pos);
                    } else {
                        self.state.student_position = Some(pos.clone());
                    }
                }
                if let Some(neighbors) = &p.emulated_neighbors {
                    self.state.emulated_neighbors.clone_from(neighbors);
                }
                self.state.revision = p.revision;
                true
            }
            ServerEvent::AircraftCreated(p) => {
                self.state.aircraft.push(p.aircraft.clone());
                true
            }
            ServerEvent::AircraftUpdated(p) => {
                if let Some(slot) = self
                    .state
                    .aircraft
                    .iter_mut()
                    .find(|a| a.aircraft_id == p.aircraft.aircraft_id)
                {
                    slot.clone_from(&p.aircraft);
                } else {
                    self.state.aircraft.push(p.aircraft.clone());
                }
                true
            }
            ServerEvent::AircraftRemoved(p) => {
                let before = self.state.aircraft.len();
                self.state
                    .aircraft
                    .retain(|a| a.aircraft_id != p.aircraft_id);
                self.state.revision = p.revision;
                self.state.aircraft.len() != before
            }
        }
    }
}

#[must_use]
pub fn matches_sector(admission: &JoinStudentResponse, local: Option<&SectorIdentity>) -> bool {
    local.is_some_and(|identity| identity.sector_id == admission.sector_id)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StreamState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
}

#[must_use]
pub fn session_summary(session: Option<&CachedSession>, stream: StreamState) -> SharedString {
    if let Some(session) = session {
        let count = session.state.aircraft.len();
        return match session.state.airport_icao.as_deref() {
            Some(icao) if !icao.is_empty() => format!("{icao} · {count} aircraft").into(),
            _ => format!("{count} aircraft").into(),
        };
    }
    if stream == StreamState::Disconnected {
        SharedString::new_static("Disconnected")
    } else {
        SharedString::new_static("Connecting…")
    }
}
