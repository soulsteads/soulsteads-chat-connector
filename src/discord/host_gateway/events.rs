//! Wire facts for the host-owned Discord policy.
use super::{
    HostGateway, HostGatewayError, HostGatewayEvent, HostGatewayPhase, HostGatewaySession,
};
use crate::discord::{HostInteractionTransport, host_interactions::dispatch::HostInteraction, id};
use serde_json::Value;

/// Decoded events for hosts that own admission. In particular, dispatches
/// may be replayed before `Resumed`; they are not authorization to act.
pub enum HostTypedGatewayEvent {
    Hello {
        resuming: bool,
    },
    Ready {
        identity: Option<HostReadyIdentity>,
        identified: bool,
    },
    Resumed,
    HeartbeatAck,
    Message(HostMessage),
    Interaction(HostInteraction),
    Ignored,
    Invalidated,
    Closed,
}

/// READY facts only: the host compares both against its REST bot identity
/// and provisioned application.
pub struct HostReadyIdentity {
    pub bot_id: String,
    pub application_id: String,
}

/// Message coordinates and content, without a routing or command decision.
pub struct HostMessage {
    pub message_id: String,
    pub channel_id: String,
    pub guild_id: Option<String>,
    pub author_id: String,
    pub author_is_bot: bool,
    pub content: String,
    pub has_attachments: bool,
}

impl HostMessage {
    /// Strip only one leading mention of the bot selected by the host.
    pub fn text_for_bot(&self, bot: &str) -> (&str, bool) {
        let text = self.content.trim();
        if !bot.is_empty() {
            for mention in [format!("<@{bot}>"), format!("<@!{bot}>")] {
                if let Some(rest) = text.strip_prefix(&mention) {
                    return (rest.trim(), true);
                }
            }
        }
        (text, false)
    }
}

impl HostGateway<'_> {
    pub fn decode_ready(packet: &Value) -> Option<HostReadyIdentity> {
        if packet["op"] != 0 || packet["t"] != "READY" {
            return None;
        }
        let data = &packet["d"];
        Some(HostReadyIdentity {
            bot_id: data["user"]["id"].as_str()?.to_owned(),
            application_id: id(&data["application"]["id"])?.to_owned(),
        })
    }

    /// The compatibility mapper only requires the message dispatch label.
    /// Keep its string/number ID handling for ordinary messages; native
    /// interactions require canonical snowflake strings instead.
    pub fn decode_message(packet: &Value) -> Option<HostMessage> {
        if packet["t"] != "MESSAGE_CREATE" {
            return None;
        }
        let data = &packet["d"];
        let author = &data["author"];
        Some(HostMessage {
            message_id: scalar_id(&data["id"])?,
            channel_id: scalar_id(&data["channel_id"])?,
            guild_id: id(&data["guild_id"]).map(str::to_owned),
            author_id: scalar_id(&author["id"])?,
            author_is_bot: author["bot"] == true,
            content: data["content"].as_str().unwrap_or("").to_owned(),
            has_attachments: match &data["attachments"] {
                Value::Null => false,
                Value::Array(items) => !items.is_empty(),
                // Unexpected attachments must not turn a caption into a command.
                _ => true,
            },
        })
    }

    pub async fn next_typed_event(
        &mut self,
        session: &mut HostGatewaySession,
        phase: &mut HostGatewayPhase,
    ) -> Result<HostTypedGatewayEvent, HostGatewayError> {
        use HostGatewayEvent as Raw;
        use HostTypedGatewayEvent as Typed;
        Ok(match self.next_event(session, phase).await? {
            Raw::Hello { resuming } => Typed::Hello { resuming },
            Raw::Ready { packet, identified } => Typed::Ready {
                identity: Self::decode_ready(&packet),
                identified,
            },
            Raw::Resumed => Typed::Resumed,
            Raw::HeartbeatAck => Typed::HeartbeatAck,
            Raw::Dispatch(packet) => match packet["t"].as_str() {
                Some("MESSAGE_CREATE") => {
                    Self::decode_message(&packet).map_or(Typed::Ignored, Typed::Message)
                }
                Some("INTERACTION_CREATE") => HostInteractionTransport::decode_dispatch(&packet)
                    .map_or(Typed::Ignored, Typed::Interaction),
                _ => Typed::Ignored,
            },
            Raw::Invalidated => Typed::Invalidated,
            Raw::Closed => Typed::Closed,
        })
    }
}

fn scalar_id(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}
