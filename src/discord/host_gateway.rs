//! Gateway wire state for hosts that own their existing Discord admission and
//! control handlers. The higher-level `Gateway` remains the typed default.

use crate::websocket::{self, Frame, Socket, WebSocketConfig};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, Interval};
use url::Url;

pub mod events;

const LIMIT: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy)]
pub enum HostGatewayPhase {
    Discovery,
    Upgrade,
    Hello,
    Identify,
    Resume,
    Ready,
}

impl HostGatewayPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Discovery => "discovery",
            Self::Upgrade => "websocket_upgrade",
            Self::Hello => "waiting_for_hello",
            Self::Identify => "waiting_for_ready",
            Self::Resume => "waiting_for_resumed",
            Self::Ready => "ready",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostGatewayError {
    #[error("Invalid Discord Gateway URL")]
    Address,
    #[error(transparent)]
    Connect(#[from] websocket::ConnectError),
    #[error("Discord Gateway transport failed")]
    Transport,
    #[error("Discord Gateway returned an invalid frame")]
    Payload,
    #[error("Discord READY missing session ID")]
    SessionId,
    #[error("heartbeat ACK not received")]
    HeartbeatAckTimeout,
}

/// Session and sequence for reconnecting with the same selected credential.
/// Do not log or persist this value.
#[derive(Default)]
pub struct HostGatewaySession {
    id: String,
    sequence: Value,
}

impl HostGatewaySession {
    pub fn session_id(&self) -> &str {
        &self.id
    }
}

pub enum HostGatewayEvent {
    Hello { resuming: bool },
    Ready { packet: Value, identified: bool },
    Resumed,
    HeartbeatAck,
    Dispatch(Value),
    Invalidated,
    Closed,
}

/// Host-selected gateway subscriptions and client identity. The host should
/// request only the intents it needs and is provisioned to use.
#[derive(Clone, Copy)]
pub struct HostGatewayIdentify<'a> {
    pub intents: u64,
    pub os: &'a str,
    pub browser: &'a str,
    pub device: &'a str,
}

pub struct HostGateway<'a> {
    socket: Socket,
    token: &'a str,
    identify: HostGatewayIdentify<'a>,
    heartbeat: Option<Interval>,
    awaiting_ack: bool,
}

impl<'a> HostGateway<'a> {
    pub async fn connect(
        raw: &str,
        token: &'a str,
        identify: HostGatewayIdentify<'a>,
        phase: &mut HostGatewayPhase,
    ) -> Result<Self, HostGatewayError> {
        let url = host_gateway_address(raw)?;
        *phase = HostGatewayPhase::Upgrade;
        let config = WebSocketConfig::default()
            .max_message_size(Some(LIMIT))
            .max_frame_size(Some(LIMIT));
        let socket = websocket::connect(url, Some(config)).await?;
        *phase = HostGatewayPhase::Hello;
        eprintln!("Discord Gateway: WebSocket upgraded (HTTP 101); waiting for HELLO");
        Ok(Self {
            socket,
            token,
            identify,
            heartbeat: None,
            awaiting_ack: false,
        })
    }

    pub async fn close(&mut self) {
        let _ = self.socket.close(None).await;
    }

    pub async fn next_event(
        &mut self,
        session: &mut HostGatewaySession,
        phase: &mut HostGatewayPhase,
    ) -> Result<HostGatewayEvent, HostGatewayError> {
        use HostGatewayError as Error;
        use HostGatewayEvent as Event;
        loop {
            let message = tokio::select! {
                _ = async {
                    if let Some(heartbeat) = &mut self.heartbeat {
                        heartbeat.tick().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    if self.awaiting_ack { return Err(Error::HeartbeatAckTimeout); }
                    self.send_heartbeat(&session.sequence).await?;
                    continue;
                },
                frame = self.socket.next() => frame,
            };
            let packet = match message {
                Some(Ok(Frame::Text(text))) => {
                    serde_json::from_str::<Value>(&text).map_err(|_| Error::Payload)?
                }
                Some(Ok(Frame::Close(close))) => {
                    let label = phase.label();
                    if let Some(close) = close {
                        let code: u16 = close.code.into();
                        eprintln!(
                            "Discord Gateway: close code={code} at stage={label}; reconnecting"
                        );
                        if matches!(code, 4007 | 4009) {
                            *session = HostGatewaySession::default();
                            return Ok(Event::Invalidated);
                        }
                    } else {
                        eprintln!(
                            "Discord Gateway: close without code at stage={label}; reconnecting"
                        );
                    }
                    return Ok(Event::Closed);
                }
                Some(Ok(_)) => continue,
                Some(Err(_)) => return Err(Error::Transport),
                None => {
                    eprintln!(
                        "Discord Gateway: stream ended at stage={}; reconnecting",
                        phase.label()
                    );
                    return Ok(Event::Closed);
                }
            };
            match packet["op"].as_u64().unwrap_or(0) {
                10 => {
                    let span = Duration::from_millis(
                        packet["d"]["heartbeat_interval"]
                            .as_u64()
                            .unwrap_or(30_000)
                            .clamp(100, 120_000),
                    );
                    self.heartbeat = Some(tokio::time::interval_at(Instant::now() + span, span));
                    self.awaiting_ack = false;
                    let resuming = !session.id.is_empty();
                    let payload = if resuming {
                        *phase = HostGatewayPhase::Resume;
                        eprintln!("Discord Gateway: HELLO received; sending RESUME");
                        json!({"op":6,"d":{"token":self.token,"session_id":session.id,"seq":session.sequence}})
                    } else {
                        *phase = HostGatewayPhase::Identify;
                        eprintln!("Discord Gateway: HELLO received; sending IDENTIFY");
                        json!({"op":2,"d":{
                            "token":self.token,
                            "intents":self.identify.intents,
                            "properties":{
                                "os":self.identify.os,
                                "browser":self.identify.browser,
                                "device":self.identify.device
                            }
                        }})
                    };
                    self.send(payload).await?;
                    return Ok(Event::Hello { resuming });
                }
                11 => {
                    self.awaiting_ack = false;
                    if matches!(phase, HostGatewayPhase::Ready) {
                        return Ok(Event::HeartbeatAck);
                    }
                    continue;
                }
                1 => {
                    self.send_heartbeat(&session.sequence).await?;
                    continue;
                }
                7 => {
                    eprintln!("Discord Gateway: server requested reconnect");
                    return Ok(Event::Closed);
                }
                9 if packet["d"] == true && !session.id.is_empty() && session.sequence.is_u64() => {
                    eprintln!("Discord Gateway: session may resume; reconnecting");
                    return Ok(Event::Closed);
                }
                9 => {
                    *session = HostGatewaySession::default();
                    eprintln!("Discord Gateway: invalid session; reconnecting");
                    return Ok(Event::Invalidated);
                }
                _ => {}
            }
            if !packet["s"].is_null() {
                session.sequence = packet["s"].clone();
            }
            match packet["t"].as_str() {
                Some("READY") => {
                    let identified = matches!(phase, HostGatewayPhase::Identify);
                    session.id = packet["d"]["session_id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .ok_or(Error::SessionId)?
                        .to_owned();
                    *phase = HostGatewayPhase::Ready;
                    eprintln!("Discord Gateway: READY; session established");
                    return Ok(Event::Ready { packet, identified });
                }
                Some("RESUMED") => {
                    *phase = HostGatewayPhase::Ready;
                    eprintln!("Discord Gateway: RESUMED; session established");
                    return Ok(Event::Resumed);
                }
                _ => return Ok(Event::Dispatch(packet)),
            }
        }
    }

    async fn send_heartbeat(&mut self, sequence: &Value) -> Result<(), HostGatewayError> {
        self.send(json!({"op":1,"d":sequence})).await?;
        self.awaiting_ack = true;
        Ok(())
    }

    async fn send(&mut self, packet: Value) -> Result<(), HostGatewayError> {
        self.socket
            .send(packet.to_string().into())
            .await
            .map_err(|_| HostGatewayError::Transport)
    }
}

pub fn host_gateway_address(raw: &str) -> Result<String, HostGatewayError> {
    let mut url = Url::parse(raw).map_err(|_| HostGatewayError::Address)?;
    if !matches!(url.scheme(), "ws" | "wss")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(HostGatewayError::Address);
    }
    // Discord requires an origin-form path, including the slash on a bare authority.
    if url.path().is_empty() {
        url.set_path("/");
    }
    let query: Vec<_> = url
        .query_pairs()
        .filter(|(key, _)| key != "v" && key != "encoding")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(query)
        .append_pair("v", "10")
        .append_pair("encoding", "json");
    Ok(url.into())
}
