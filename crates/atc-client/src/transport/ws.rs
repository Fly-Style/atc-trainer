//! WebSocket adapter: connect to `/api/v1/ws`, decode envelopes into
//! [`ServerEvent`]s, and forward them to the caller on a Tokio channel.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static CLIENT_ID_SEQ: AtomicU64 = AtomicU64::new(1);

/// Generate a monotonic client-local message/correlation ID without depending on `atc-server`.
#[must_use]
pub(crate) fn next_client_id() -> String {
    let seq = CLIENT_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("cli_{seq:016x}")
}

use atc_shared::ids::SessionId;
use atc_shared::protocol::{ClientEvent, OutgoingWsEnvelope, ServerEvent, WsEnvelope};
use futures_util::{SinkExt, StreamExt};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::protocol::Message as WsMessage;

#[derive(Debug, Error)]
pub enum WsClientError {
    #[error("connect: {0}")]
    Connect(String),
    #[error("transport: {0}")]
    Transport(String),
    #[error("decode: {0}")]
    Decode(#[from] serde_json::Error),
}

#[derive(Clone, Debug)]
pub struct WsCommandSender {
    tx: mpsc::UnboundedSender<ClientEvent>,
}

impl WsCommandSender {
    /// Queues a client event for the socket pump.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket pump has closed its command channel.
    pub fn send(&self, event: ClientEvent) -> Result<(), WsClientError> {
        self.tx
            .send(event)
            .map_err(|_| WsClientError::Transport("websocket command channel closed".into()))
    }
}

/// A live WebSocket session: incoming `ServerEvent`s arrive on `events`, and
/// dropping `close` closes the socket via the cancellation channel.
pub struct WsSession {
    pub events: mpsc::UnboundedReceiver<ServerEvent>,
    pub commands: WsCommandSender,
    pub close: oneshot::Sender<()>,
}

/// Open a WebSocket and spawn the pump task. Returns once the upgrade has
/// succeeded; events arrive asynchronously on the returned receiver.
///
/// # Errors
///
/// Returns an error if the server address is invalid or the WebSocket upgrade fails.
pub async fn open(
    ws_base: &str,
    token: &str,
    session_id: &SessionId,
) -> Result<WsSession, WsClientError> {
    let url = format!(
        "{ws_base}/api/v1/ws?token={token}&session_id={}",
        session_id.as_str()
    );
    let (stream, _resp) = tokio_tungstenite::connect_async(&url)
        .await
        .map_err(|e| WsClientError::Connect(e.to_string()))?;

    let (tx, rx) = mpsc::unbounded_channel();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (close_tx, mut close_rx) = oneshot::channel::<()>();
    let session_id = session_id.clone();
    tokio::spawn(async move {
        let (mut sink, mut s) = stream.split();
        loop {
            tokio::select! {
                _ = &mut close_rx => break,
                outbound = cmd_rx.recv() => {
                    let Some(outbound) = outbound else { break };
                    let message_id = next_client_id();
                    let envelope = OutgoingWsEnvelope {
                        type_: client_event_type(&outbound),
                        message_id: &message_id,
                        session_id: &session_id,
                        sent_at: time::OffsetDateTime::now_utc(),
                        payload: &outbound,
                    };
                    let Ok(text) = serde_json::to_string(&envelope) else {
                        continue;
                    };
                    if sink.send(WsMessage::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                msg = s.next() => {
                    let Some(Ok(msg)) = msg else { break };
                    match msg {
                        WsMessage::Text(t) => {
                            if let Ok(ev) = decode_envelope(&t) {
                                if tx.send(ev).is_err() {
                                    break;
                                }
                            }
                        }
                        WsMessage::Close(_) => break,
                        _ => {}
                    }
                }
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), sink.close()).await;
    });
    Ok(WsSession {
        events: rx,
        commands: WsCommandSender { tx: cmd_tx },
        close: close_tx,
    })
}

/// Decodes an incoming server event envelope.
///
/// # Errors
///
/// Returns an error if the text is invalid JSON or does not match the envelope schema.
pub fn decode_envelope(text: &str) -> Result<ServerEvent, WsClientError> {
    let env: WsEnvelope<ServerEvent> = serde_json::from_str(text)?;
    Ok(env.payload)
}

const fn client_event_type(event: &ClientEvent) -> &'static str {
    match event {
        ClientEvent::TrainerCommand(_) => "trainer_command",
        ClientEvent::StudentCommand(_) => "student_command",
    }
}

#[cfg(test)]
mod tests {
    use super::{open, Duration, SessionId, StreamExt, WsMessage, WsSession};

    #[tokio::test]
    async fn dropping_the_command_sender_closes_the_session_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let peer = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(socket).await.unwrap();
            socket.next().await
        });
        let WsSession {
            commands,
            events: _events,
            close: _close,
        } = open(
            &format!("ws://{address}"),
            "test",
            &SessionId::new("session"),
        )
        .await
        .unwrap();

        drop(commands);
        let frame = tokio::time::timeout(Duration::from_secs(3), peer)
            .await
            .expect("peer should receive a Close frame")
            .unwrap();
        assert!(matches!(frame, Some(Ok(WsMessage::Close(_)))), "{frame:?}");
    }
}
