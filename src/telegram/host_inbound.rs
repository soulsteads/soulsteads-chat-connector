//! Bot API updates for hosts that own offset advancement and event admission.
use super::{
    BotApi, BotApiError, BotApiReply, BotApprovalReaction, MentionMetadata,
    reactions::parse_host_reaction,
};
use serde_json::{Number, Value, json};
use std::fmt;

/// Keep strings and exact JSON numbers distinct: permissive legacy routing
/// may display either, while callback/receipt authority requires integers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotScalar {
    String(String),
    Number(Number),
}

impl BotScalar {
    pub(super) fn decode(value: &Value) -> Option<Self> {
        match value {
            Value::String(value) => Some(Self::String(value.clone())),
            Value::Number(value) => Some(Self::Number(value.clone())),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Number(value) => value.as_i64(),
            Self::String(_) => None,
        }
    }
}

impl fmt::Display for BotScalar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(value) => f.write_str(value),
            Self::Number(value) => value.fmt(f),
        }
    }
}

pub(super) fn read_scalar(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_number().map(ToString::to_string))
        .unwrap_or_default()
}

#[derive(Debug)]
pub struct BotIdentity {
    pub acknowledged: bool,
    pub id: Option<BotScalar>,
    pub username: Option<BotScalar>,
    pub is_bot: Option<bool>,
}

/// Compatibility projection for hosts with a legacy JSON normalization API.
/// `reply_id` and `chat_type` preserve arbitrary historical JSON values;
/// use [`BotMessageContext`] and [`BotReplyContext`] for authority checks.
pub struct BotLegacyMessage<'a> {
    pub room: String,
    pub user: String,
    pub text: &'a str,
    pub topic: Option<&'a Number>,
    pub reply_id: &'a Value,
    pub reply_user: Option<String>,
    pub reply_is_bot: bool,
    pub chat_type: &'a Value,
    pub is_forum_topic: bool,
    pub direct: bool,
}

impl<'a> BotLegacyMessage<'a> {
    pub fn decode(value: &'a Value) -> Self {
        let chat = &value["chat"];
        let reply = &value["reply_to_message"];
        let is_topic = value["is_topic_message"] == true;
        Self {
            room: read_scalar(&chat["id"]),
            user: read_scalar(&value["from"]["id"]),
            text: value["text"].as_str().unwrap_or_default(),
            topic: value["message_thread_id"].as_number().filter(|_| is_topic),
            reply_id: &reply["message_id"],
            reply_user: reply["from"].get("id").map(read_scalar),
            reply_is_bot: reply["from"]["is_bot"] == true,
            chat_type: &chat["type"],
            is_forum_topic: chat["is_forum"] == true && is_topic,
            direct: chat["type"] == "private",
        }
    }
}

#[derive(Debug)]
pub struct BotSender {
    pub id: Option<BotScalar>,
    /// A missing or malformed value is not evidence of a non-bot sender.
    pub is_bot: Option<bool>,
    pub language_code: Option<String>,
}

impl BotSender {
    fn decode(value: &Value) -> Self {
        Self {
            id: BotScalar::decode(&value["id"]),
            is_bot: value["is_bot"].as_bool(),
            language_code: value["language_code"].as_str().map(str::to_owned),
        }
    }
}

#[derive(Debug)]
pub struct BotMessageContext {
    pub chat_id: Option<BotScalar>,
    pub chat_type: Option<String>,
    pub message_id: Option<BotScalar>,
    pub thread_id: Option<BotScalar>,
    /// Explicit null and other malformed values are not absent fields.
    pub thread_id_present: bool,
    pub is_topic_message: bool,
    pub date: Option<i64>,
    pub sender: BotSender,
}

impl BotMessageContext {
    pub fn decode(value: &Value) -> Self {
        Self {
            chat_id: BotScalar::decode(&value["chat"]["id"]),
            chat_type: value["chat"]["type"].as_str().map(str::to_owned),
            message_id: BotScalar::decode(&value["message_id"]),
            thread_id: BotScalar::decode(&value["message_thread_id"]),
            thread_id_present: value.get("message_thread_id").is_some(),
            is_topic_message: value["is_topic_message"] == true,
            date: value["date"].as_i64(),
            sender: BotSender::decode(&value["from"]),
        }
    }
}

#[derive(Debug)]
pub struct BotMessageText {
    pub text: String,
    /// A caption remains attachment provenance even if `text` also occurs.
    pub has_caption: bool,
    mentions: MentionMetadata,
    chat_title: Option<String>,
}

impl BotMessageText {
    /// An exact mention and, for a leading address, its UTF-8 end offset.
    /// The host decides whether an address is admissible and how to use it.
    pub fn mentions(&self, username: &str) -> (bool, Option<usize>) {
        self.mentions.mentions(&self.text, username)
    }
}

#[derive(Debug)]
pub struct BotReplyContext {
    pub message_id: Option<BotScalar>,
    pub sender: BotSender,
}

#[derive(Debug)]
pub struct BotInboundMessage {
    pub context: BotMessageContext,
    pub reply: Option<BotReplyContext>,
    pub text: BotMessageText,
    pub attachments: Vec<BotInboundAttachment>,
}

impl BotInboundMessage {
    /// A bounded display title for group and channel chats. Private user
    /// names are never exposed through this accessor.
    pub fn chat_title(&self) -> Option<&str> {
        self.text.chat_title.as_deref()
    }

    pub fn decode(value: &Value) -> Self {
        let caption = value["caption"].as_str();
        let (text, entities) = match value["text"].as_str() {
            Some(text) => (text, &value["entities"]),
            None => (caption.unwrap_or_default(), &value["caption_entities"]),
        };
        Self {
            context: BotMessageContext::decode(value),
            reply: value
                .get("reply_to_message")
                .filter(|reply| reply.is_object())
                .map(|reply| BotReplyContext {
                    message_id: BotScalar::decode(&reply["message_id"]),
                    sender: BotSender::decode(&reply["from"]),
                }),
            text: BotMessageText {
                text: text.to_owned(),
                has_caption: caption.is_some(),
                // The host path historically has no standalone SDK mention cap.
                mentions: MentionMetadata::decode(text, entities, usize::MAX),
                chat_title: matches!(
                    value["chat"]["type"].as_str(),
                    Some("group" | "supergroup" | "channel")
                )
                .then(|| crate::bounded_chat_label(value["chat"]["title"].as_str()))
                .flatten(),
            },
            attachments: BotInboundAttachment::decode_all(value),
        }
    }
}

#[test]
fn discovery_title_excludes_private_names_and_strips_control_characters() {
    let message = |kind| {
        BotInboundMessage::decode(&serde_json::json!({
            "chat":{"type":kind,"title":"Team\u{202e}\n Ops","first_name":"Private name"},
            "text":"message content"
        }))
    };
    for kind in ["channel", "group", "supergroup"] {
        assert_eq!(message(kind).chat_title(), Some("Team Ops"));
    }
    assert_eq!(message("private").chat_title(), None);
}

#[derive(Debug)]
pub struct BotInboundAttachment {
    pub kind: &'static str,
    pub file_id: String,
    pub mime_type: String,
    pub size: Option<Number>,
    pub file_name: Option<String>,
}

impl BotInboundAttachment {
    pub fn decode_all(message: &Value) -> Vec<Self> {
        let mut attachments = Vec::new();
        if let Some(photos) = message["photo"].as_array() {
            let mut best: Option<(f64, Self)> = None;
            let mut last = None;
            for photo in photos.iter().filter(|photo| photo.is_object()) {
                let id = read_scalar(&photo["file_id"]);
                if id.is_empty() {
                    continue;
                }
                let candidate = Self {
                    kind: "photo",
                    file_id: id,
                    mime_type: "image/jpeg".into(),
                    size: photo["file_size"].as_number().cloned(),
                    file_name: None,
                };
                if let Some(size) = candidate.size.as_ref().and_then(Number::as_f64) {
                    // Keep the last rendition on equal sizes, or the last valid
                    // rendition if the provider reported no sizes at all.
                    if best
                        .as_ref()
                        .is_none_or(|(best, _)| size.total_cmp(best).is_ge())
                    {
                        best = Some((size, candidate));
                    }
                } else {
                    last = Some(candidate);
                }
            }
            attachments.extend(best.map(|(_, candidate)| candidate).or(last));
        }
        let animation = message["animation"]["file_id"]
            .as_str()
            .filter(|id| !id.is_empty());
        for (kind, mime, has_filename) in [
            ("document", "application/octet-stream", true),
            ("video", "video/mp4", true),
            ("video_note", "video/mp4", false),
            ("audio", "audio/mpeg", true),
            ("voice", "audio/ogg", false),
            ("animation", "video/mp4", true),
            ("sticker", "image/webp", false),
        ] {
            let file = &message[kind];
            let id = read_scalar(&file["file_id"]);
            if id.is_empty() || (kind == "document" && animation == Some(id.as_str())) {
                continue;
            }
            attachments.push(Self {
                kind,
                file_id: id,
                mime_type: file["mime_type"].as_str().unwrap_or(mime).to_owned(),
                size: file["file_size"].as_number().cloned(),
                file_name: file["file_name"]
                    .as_str()
                    .filter(|_| has_filename)
                    .map(str::to_owned),
            });
        }
        attachments
    }
}

#[derive(Debug)]
pub struct BotCallback {
    pub id: Option<String>,
    pub data: Option<String>,
    pub sender: BotSender,
    pub message: Option<BotMessageContext>,
}

impl BotCallback {
    fn decode(value: &Value) -> Self {
        Self {
            id: value["id"].as_str().map(str::to_owned),
            data: value["data"].as_str().map(str::to_owned),
            sender: BotSender::decode(&value["from"]),
            message: value
                .get("message")
                .filter(|message| message.is_object())
                .map(BotMessageContext::decode),
        }
    }
}

#[derive(Debug)]
pub struct BotUpdate {
    pub id: Option<i64>,
    pub message: Option<BotInboundMessage>,
    /// Distinguishes an actual `message` update from the legacy bare input.
    pub wrapped_message: bool,
    /// Presence (even with invalid fields) takes the callback branch.
    pub callback: Option<BotCallback>,
}

impl BotUpdate {
    /// Decode a poll member or a legacy bare message. No host gate is applied.
    pub fn decode(value: &Value) -> Self {
        let wrapped = value["message"].is_object();
        let body = if wrapped { &value["message"] } else { value };
        Self {
            id: value["update_id"].as_i64(),
            message: (wrapped || body.get("chat").is_some())
                .then(|| BotInboundMessage::decode(body)),
            wrapped_message: wrapped,
            callback: value.get("callback_query").map(BotCallback::decode),
        }
    }
}

#[derive(Debug)]
pub struct BotUpdateBatch {
    pub acknowledged: bool,
    /// `None` is a non-array result, not an empty acknowledged batch.
    pub updates: Option<Vec<BotUpdate>>,
}

/// A host poll row retains the ordinary update (including its original ID)
/// even if the provider reaction was ineligible or malformed.
#[derive(Debug)]
pub struct BotUpdateWithReaction {
    pub update: BotUpdate,
    pub reaction: Option<BotApprovalReaction>,
}

#[derive(Debug)]
pub struct BotUpdateBatchWithReactions {
    pub acknowledged: bool,
    /// Same provider order and non-array distinction as `BotUpdateBatch`.
    pub updates: Option<Vec<BotUpdateWithReaction>>,
}

impl BotApi<'_> {
    /// Ordinary startup identity. This is deliberately not readiness proof.
    pub async fn identity(&self) -> Result<BotIdentity, BotApiError> {
        let BotApiReply {
            result,
            acknowledged,
        } = self.request("POST", "getMe", json!({})).await?;
        Ok(BotIdentity {
            acknowledged,
            id: BotScalar::decode(&result["id"]),
            username: BotScalar::decode(&result["username"]),
            is_bot: result["is_bot"].as_bool(),
        })
    }

    /// Read one provider batch in provider order. The host owns the offset.
    pub async fn poll_updates(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
        allow_callbacks: bool,
    ) -> Result<BotUpdateBatch, BotApiError> {
        let BotApiReply {
            result,
            acknowledged,
        } = self.poll_raw(offset, wait_seconds, allow_callbacks).await?;
        Ok(BotUpdateBatch {
            acknowledged,
            updates: result
                .as_array()
                .map(|updates| updates.iter().map(BotUpdate::decode).collect()),
        })
    }

    /// Opt into individual approval reactions in the *same* host-owned poll
    /// as messages and callbacks. Never run this alongside another poller for
    /// the bot. Telegram requires chat administrator access and explicit
    /// subscription to deliver these updates; this method changes no roles.
    ///
    /// The host still owns offset advancement, admission, receipt binding,
    /// expiry and one-use decisions. The legacy projection is preserved even
    /// when the response was unacknowledged; reaction facts are not exposed
    /// unless the response had unambiguous success and the update ID was unique and
    /// within the requested offset. Only rows containing `update_id` and
    /// `message_reaction` with no other top-level fields can yield a reaction.
    pub async fn poll_updates_with_approval_reactions(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
        allow_callbacks: bool,
        allow_approval_reactions: bool,
    ) -> Result<BotUpdateBatchWithReactions, BotApiError> {
        let (
            BotApiReply {
                result,
                acknowledged,
            },
            reaction_acknowledged,
        ) = self
            .poll_host_raw(
                offset,
                wait_seconds,
                allow_callbacks,
                allow_approval_reactions,
            )
            .await?;
        let updates = result.as_array().map(|rows| {
            let mut seen = std::collections::HashSet::new();
            let mut duplicated = std::collections::HashSet::new();
            if reaction_acknowledged && allow_approval_reactions {
                for id in rows.iter().filter_map(|row| row["update_id"].as_i64()) {
                    if !seen.insert(id) {
                        duplicated.insert(id);
                    }
                }
            }
            rows.iter()
                .map(|row| {
                    let update = BotUpdate::decode(row);
                    let reaction = update
                        .id
                        .filter(|id| {
                            reaction_acknowledged
                                && allow_approval_reactions
                                && *id >= 0
                                && offset.is_none_or(|offset| *id >= offset)
                                && !duplicated.contains(id)
                        })
                        .and_then(|id| {
                            // `id` already establishes `update_id`. Reject
                            // any extra field, even for an unknown event type.
                            let fields = row.as_object().filter(|fields| fields.len() == 2)?;
                            parse_host_reaction(id, fields.get("message_reaction")?)
                        });
                    BotUpdateWithReaction { update, reaction }
                })
                .collect()
        });
        Ok(BotUpdateBatchWithReactions {
            acknowledged,
            updates,
        })
    }

    pub async fn download_attachment(
        &self,
        attachment: &BotInboundAttachment,
        maximum: u64,
    ) -> Result<(String, Vec<u8>), BotApiError> {
        self.download_file(&json!(attachment.file_id), maximum)
            .await
    }
}
