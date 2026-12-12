use std::sync::{Arc, Mutex};

use atc_shared::ids::{ConnectionId, SessionId};
use atc_shared::protocol::{
    ClientEvent, CommandRejectedPayload, HelloPayload, OutgoingWsEnvelope, ServerEvent, WsEnvelope,
};
use atc_shared::role::Role;
use atc_shared::session::ConnectionState;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use time::OffsetDateTime;
use tokio::sync::broadcast;

use crate::app::AppState;
use crate::auth::TokenSubject;
use crate::logging::{ACTOR_STUDENT, POSITION_STATUS_CONNECTED, POSITION_STATUS_DISCONNECTED};
use crate::sessions::{lock_session, prefixed_id, SessionRecord};

#[derive(Debug, Deserialize)]
pub struct WsQuery {
    pub token: String,
    pub session_id: String,
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Query(q): Query<WsQuery>,
) -> Response {
    // Validate the token + session before upgrading.
    let Some(subject) = state.tokens.lookup(&q.token) else {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    };
    let Some(arc) = state.registry.get(q.session_id.as_str()) else {
        return (StatusCode::NOT_FOUND, "session_not_found").into_response();
    };
    // Student tokens must be bound to this exact session.
    if let TokenSubject::Student {
        session_id: bound, ..
    } = &subject
    {
        if bound.as_str() != q.session_id {
            return (StatusCode::FORBIDDEN, "forbidden").into_response();
        }
    }
    let role = match subject {
        TokenSubject::Trainer { .. } => Role::Trainer,
        TokenSubject::Student { .. } => Role::Student,
    };

    let Ok((session_id, receiver)) =
        lock_session(&arc).map(|rec| (rec.session_id.clone(), rec.broadcaster.subscribe()))
    else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "internal_error").into_response();
    };
    ws.on_upgrade(move |socket| {
        handle_socket(socket, state, arc, session_id, role, subject, receiver)
    })
}

/// Ensures connection state is cleared on normal close, early error return, or task cancellation.
struct ConnectionGuard {
    arc: Arc<Mutex<SessionRecord>>,
    subject: TokenSubject,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let disconnect_log = if let Ok(mut rec) = lock_session(&self.arc) {
            match &self.subject {
                TokenSubject::Trainer { trainer_id } => {
                    if let Some(trainer) = rec
                        .trainers
                        .iter_mut()
                        .find(|trainer| trainer.trainer_id == *trainer_id)
                    {
                        trainer.connected = false;
                    }
                    None
                }
                TokenSubject::Student { .. } => {
                    let log = Arc::clone(&rec.log);
                    rec.student_position.as_mut().map(|position| {
                        position.connection_state = ConnectionState::Disconnected;
                        (
                            log,
                            position.position_type,
                            position
                                .position_callsign
                                .as_ref()
                                .map(|c| c.as_str().to_owned()),
                            position.frequency_mhz.clone(),
                        )
                    })
                }
            }
        } else {
            None
        };
        if let Some((log, position_type, callsign, frequency)) = disconnect_log {
            log.write_position_active(
                ACTOR_STUDENT,
                position_type,
                callsign.as_deref(),
                frequency.as_deref(),
                POSITION_STATUS_DISCONNECTED,
            );
        }
    }
}

async fn handle_socket(
    socket: WebSocket,
    state: AppState,
    arc: Arc<Mutex<SessionRecord>>,
    session_id: SessionId,
    role: Role,
    subject: TokenSubject,
    mut receiver: broadcast::Receiver<Arc<ServerEvent>>,
) {
    let (mut sink, mut stream) = socket.split();

    let connection_id = ConnectionId::new(prefixed_id("conn_", 8));

    // Send hello.
    let hello = ServerEvent::Hello(HelloPayload {
        connection_id,
        role,
    });
    if send_event(&mut sink, &session_id, &hello).await.is_err() {
        return;
    }

    // Mark connected and send full session snapshot. Guard guarantees disconnect cleanup.
    let (snapshot, connect_log) = {
        let Ok(mut rec) = lock_session(&arc) else {
            return;
        };
        rec.ensure_sim_task(&arc);
        let connect_log = match &subject {
            TokenSubject::Trainer { trainer_id } => {
                if let Some(trainer) = rec
                    .trainers
                    .iter_mut()
                    .find(|trainer| trainer.trainer_id == *trainer_id)
                {
                    trainer.connected = true;
                }
                None
            }
            TokenSubject::Student { .. } => {
                let log = Arc::clone(&rec.log);
                rec.student_position.as_mut().map(|position| {
                    position.connection_state = ConnectionState::Connected;
                    (
                        log,
                        position.position_type,
                        position
                            .position_callsign
                            .as_ref()
                            .map(|c| c.as_str().to_owned()),
                        position.frequency_mhz.clone(),
                    )
                })
            }
        };
        (rec.to_state(), connect_log)
    };
    if let Some((log, position_type, callsign, frequency)) = connect_log {
        log.write_position_active(
            ACTOR_STUDENT,
            position_type,
            callsign.as_deref(),
            frequency.as_deref(),
            POSITION_STATUS_CONNECTED,
        );
    }
    let snapshot_revision = snapshot.revision;
    let snapshot = ServerEvent::SessionState(Box::new(snapshot));
    let guard = ConnectionGuard { arc, subject };

    if send_event(&mut sink, &session_id, &snapshot).await.is_err() {
        return;
    }

    // Pump: forward broadcast events to client and dispatch inbound commands.
    loop {
        tokio::select! {
            ev = receiver.recv() => {
                match ev {
                    Ok(ev) => {
                        let revision = match &*ev {
                            ServerEvent::SessionUpdated(payload) => Some(payload.revision),
                            ServerEvent::AircraftCreated(payload) | ServerEvent::AircraftUpdated(payload) => {
                                Some(payload.aircraft.revision)
                            }
                            ServerEvent::AircraftRemoved(payload) => Some(payload.revision),
                            _ => None,
                        };
                        if revision.is_some_and(|revision| revision <= snapshot_revision) {
                            continue;
                        }
                        if send_event(&mut sink, &session_id, &ev).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            msg = stream.next() => {
                match msg {
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(mut env) = serde_json::from_str::<WsEnvelope<ClientEvent>>(&text) {
                            let correlation_id = std::mem::take(match &mut env.payload {
                                ClientEvent::TrainerCommand(cmd) => &mut cmd.correlation_id,
                                ClientEvent::StudentCommand(cmd) => &mut cmd.correlation_id,
                            });
                            if let Err(err) = crate::commands::handle_client_event(
                                &state,
                                &session_id,
                                &guard.subject,
                                env.payload,
                            )
                            .await
                            {
                                tracing::debug!(
                                    session_id = session_id.as_str(),
                                    error = %err,
                                    "rejected client ws command"
                                );
                                let rejected = ServerEvent::CommandRejected(CommandRejectedPayload {
                                    correlation_id, code: err.code().into(), message: err.to_string(),
                                });
                                if send_event(&mut sink, &session_id, &rejected).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

async fn send_event<S>(sink: &mut S, session_id: &SessionId, ev: &ServerEvent) -> Result<(), ()>
where
    S: SinkExt<Message> + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::fmt::Debug,
{
    let message_id = prefixed_id("srv_", 10);
    let envelope = OutgoingWsEnvelope {
        type_: server_event_type(ev),
        message_id: &message_id,
        session_id,
        sent_at: OffsetDateTime::now_utc(),
        payload: ev,
    };
    let text = serde_json::to_string(&envelope).map_err(|_| ())?;
    sink.send(Message::Text(text.into())).await.map_err(|_| ())
}

const fn server_event_type(ev: &ServerEvent) -> &'static str {
    match ev {
        ServerEvent::Hello(_) => "hello",
        ServerEvent::SessionState(_) => "session_state",
        ServerEvent::SessionUpdated(_) => "session_updated",
        ServerEvent::AircraftCreated(_) => "aircraft_created",
        ServerEvent::AircraftUpdated(_) => "aircraft_updated",
        ServerEvent::AircraftRemoved(_) => "aircraft_removed",
        ServerEvent::CommandRejected(_) => "command_rejected",
        ServerEvent::SystemNotice(_) => "system_notice",
    }
}
