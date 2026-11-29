use std::fmt::{self, Write as _};
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::sync::mpsc::{self, SyncSender};

use atc_shared::ids::{AircraftId, SessionId};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

const LOG_CHANNEL_CAPACITY: usize = 256;

/// Per-session log sink. Writes one human-readable line per accepted action,
/// offloading file I/O to a background thread so Tokio workers never block.
pub struct SessionLog {
    session_id: SessionId,
    writer: Option<SyncSender<String>>,
}

impl SessionLog {
    pub fn new(session_id: SessionId, log_dir: Option<&Path>) -> std::io::Result<Self> {
        let writer = if let Some(dir) = log_dir {
            std::fs::create_dir_all(dir)?;
            let path = dir.join(format!("{}.log", session_id.as_str()));
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            let (tx, rx) = mpsc::sync_channel::<String>(LOG_CHANNEL_CAPACITY);
            std::thread::Builder::new()
                .name("atc-session-log".into())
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
            Some(tx)
        } else {
            None
        };
        Ok(Self { session_id, writer })
    }

    pub fn write(
        &self,
        actor: &str,
        aircraft: Option<&AircraftId>,
        action: &str,
        result: impl fmt::Display,
    ) {
        let mut line = String::with_capacity(128);
        if let Ok(ts) = OffsetDateTime::now_utc().format(&Rfc3339) {
            line.push_str(&ts);
        }
        let _ = write!(
            line,
            " session={} actor={actor}",
            self.session_id.as_str()
        );
        if let Some(id) = aircraft {
            let _ = write!(line, " aircraft={}", id.as_str());
        }
        let _ = writeln!(line, " action={action} result=\"{result}\"");

        tracing::info!(target: "session_log", "{}", line.trim_end());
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
