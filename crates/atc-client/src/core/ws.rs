//! WebSocket adapter: connect to `/api/v1/ws`, decode envelopes into
//! [`ServerEvent`]s, and forward them to the caller on a Tokio channel.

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
    pub fn send(&self, event: ClientEvent) -> Result<(), WsClientError> {
        self.tx
            .send(event)
            .map_err(|_| WsClientError::Transport("websocket command channel closed".into()))
    }
}

/// A live WebSocket session: incoming `ServerEvent`s arrive on `events`, and
/// dropping `_close` closes the socket via the cancellation channel.
pub struct WsSession {
    pub events: mpsc::UnboundedReceiver<ServerEvent>,
    pub commands: WsCommandSender,
    pub _close: oneshot::Sender<()>,
}

/// Open a WebSocket and spawn the pump task. Returns once the upgrade has
/// succeeded; events arrive asynchronously on the returned receiver.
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
        let mut id_buf = [0u8; 20];
        id_buf[..4].copy_from_slice(b"cli_");
        loop {
            tokio::select! {
                _ = &mut close_rx => {
                    let _ = sink.send(WsMessage::Close(None)).await;
                    break;
                }
                outbound = cmd_rx.recv() => {
                    let Some(outbound) = outbound else { break };
                    atc_server::sessions::fill_random_alphanumeric(&mut id_buf[4..]);
                    let message_id = std::str::from_utf8(&id_buf).unwrap_or("cli_");
                    let envelope = OutgoingWsEnvelope {
                        type_: client_event_type(&outbound),
                        message_id,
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
    });
    Ok(WsSession {
        events: rx,
        commands: WsCommandSender { tx: cmd_tx },
        _close: close_tx,
    })
}

/// Pure decoder used by the pump task and by the unit tests.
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
