//! Messages and attachments in explicitly selected, already-joined unencrypted Matrix rooms.
mod attachments;
mod choices;
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
pub(crate) use attachments::MatrixAttachment;
pub use choices::{
    MatrixApprovalDecision, MatrixApprovalMenu, MatrixApprovalSelection, MatrixApprovalSync,
    MatrixChoice, MatrixChoiceKey, MatrixChoiceMenu, MatrixChoiceSelection, MatrixChoiceSync,
    MatrixInteraction, MatrixInteractionSync,
};
use reqwest::{Url, header::HeaderValue};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(35);
const POLL_MS: &str = "20000";
const MAX_ROOMS: usize = 64;
const MAX_TIMELINE: usize = 25;
const MAX_TEXT: usize = 16_384;

/// Construct a matrix.to link for a room event without changing routing policy.
/// IDs must have the correct sigils, nonempty content, and no whitespace or control characters.
pub fn event_permalink(room: &str, event: &str) -> Result<String, Error> {
    let valid = |id: &str, sigil: char| {
        (2..=255).contains(&id.len())
            && id.starts_with(sigil)
            && !id.chars().any(|c| c.is_whitespace() || c.is_control())
    };
    if !valid(room, '!') || !valid(event, '$') {
        return Err(Error::Payload);
    }
    fn segment(value: &str) -> String {
        let mut escaped = String::new();
        for b in value.bytes() {
            if b.is_ascii_alphanumeric()
                || matches!(b, b'-' | b'.' | b'_' | b'~' | b'!' | b'$' | b':')
            {
                escaped.push(char::from(b));
            } else {
                use std::fmt::Write;
                write!(&mut escaped, "%{b:02X}").expect("writing to String");
            }
        }
        escaped
    }
    Ok(format!(
        "https://matrix.to/#/{}/{}",
        segment(room),
        segment(event)
    ))
}

/// Serialize a notice from plain text and optional HTML already rendered by
/// the caller. This helper does not send the notice or choose a destination.
pub fn notice_payload(body: &str, html: Option<&str>) -> Value {
    match html {
        Some(html) => {
            json!({"msgtype":"m.notice","body":body,"format":"org.matrix.custom.html","formatted_body":html})
        }
        None => json!({"msgtype":"m.notice","body":body}),
    }
}

/// Return the message without its compatibility quote when the event
/// contains a rich fallback and explicitly replies to a message.
pub fn strip_rich_reply_fallback(body: &str, rich_fallback: bool, explicit_reply: bool) -> &str {
    if !rich_fallback || !explicit_reply {
        return body;
    }
    let mut lines = body.split_inclusive('\n');
    let mut offset = 0;
    let mut saw_quote = false;
    for line in lines.by_ref() {
        let content = line.strip_suffix('\n').unwrap_or(line);
        if content.starts_with("> ") {
            saw_quote = true;
            offset += line.len();
        } else if saw_quote && content.is_empty() {
            offset += line.len();
            return &body[offset..];
        } else {
            return body;
        }
    }
    body
}

/// One successful incremental sync. The caller should checkpoint
/// `next_batch` only after durably handling the messages and any gaps.
#[derive(Debug)]
pub struct Batch {
    pub next_batch: String,
    pub messages: Vec<Message>,
    /// Rooms for which Matrix truncated the timeline. No history is backfilled.
    pub limited_rooms: Vec<String>,
}

pub struct Matrix {
    user_id: String,
    rooms: BTreeSet<String>,
    base: Url,
    client: reqwest::Client,
    authorization: HeaderValue,
    connector: Arc<()>,
}

impl Matrix {
    /// Connect to an operator-selected HTTPS homeserver and resolve the
    /// token's actual user via whoami. No login, join, or discovery is done.
    pub async fn connect(
        homeserver: &str,
        token: &str,
        rooms: impl IntoIterator<Item = String>,
    ) -> Result<Self, Error> {
        let base = Url::parse(homeserver).map_err(|_| Error::Configuration)?;
        if (base.scheme() != "https"
            && !(cfg!(test) && base.scheme() == "http" && base.host_str() == Some("127.0.0.1")))
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || token.is_empty()
            || token.len() > 4096
            || !token.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Error::Configuration);
        }
        let mut allowed = BTreeSet::new();
        for room in rooms {
            if !valid_id(&room, '!') {
                return Err(Error::Configuration);
            }
            allowed.insert(room);
            if allowed.len() > MAX_ROOMS {
                return Err(Error::Configuration);
            }
        }
        if allowed.is_empty() {
            return Err(Error::Configuration);
        }
        let mut authorization =
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        let client = http::client(TIMEOUT)?;
        let response = http::body_json(
            client
                .get(endpoint(&base, &["account", "whoami"])?)
                .header(reqwest::header::AUTHORIZATION, authorization.clone()),
        )
        .await?;
        let user_id = id(&response["user_id"], '@').ok_or(Error::Payload)?.into();
        Ok(Self {
            user_id,
            rooms: allowed,
            base,
            client,
            authorization,
            connector: Arc::new(()),
        })
    }

    /// The authenticated account's user ID, used to filter our own events.
    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    /// Start with `None` to get a checkpoint without delivering old history.
    /// Subsequent calls pass the saved `next_batch` as `since`.
    pub async fn sync(&self, since: Option<&str>) -> Result<Batch, Error> {
        Ok(self.sync_with_choices(since, &[]).await?.batch)
    }

    /// Sync ordinary messages and reactions to explicitly supplied active menus.
    /// Pass an empty list to keep the default message-only timeline filter.
    pub async fn sync_with_choices(
        &self,
        since: Option<&str>,
        menus: &[&MatrixChoiceMenu],
    ) -> Result<MatrixChoiceSync, Error> {
        let ordered = self.sync_interaction_events(since, menus).await?;
        let mut batch = Batch {
            next_batch: ordered.next_batch,
            messages: vec![],
            limited_rooms: ordered.limited_rooms,
        };
        let mut selections = vec![];
        for event in ordered.events {
            match event {
                MatrixInteraction::Message(message) => batch.messages.push(message),
                MatrixInteraction::Choice(selection) => selections.push(selection),
                MatrixInteraction::Approval(_) => unreachable!("raw sync never projects approvals"),
            }
        }
        Ok(MatrixChoiceSync { batch, selections })
    }

    async fn sync_interaction_events(
        &self,
        since: Option<&str>,
        menus: &[&MatrixChoiceMenu],
    ) -> Result<MatrixInteractionSync, Error> {
        if menus.len() > 64 {
            return Err(Error::Configuration);
        }
        if menus.iter().any(|menu| !menu.belongs_to(self)) {
            return Err(Error::WrongDestination);
        }
        if since.is_some_and(|cursor| !valid_cursor(cursor)) {
            return Err(Error::Configuration);
        }
        let mut url = endpoint(&self.base, &["sync"])?;
        let initial = since.is_none();
        let filter = json!({
            "presence": {"types": []},
            "account_data": {"types": []},
            "room": {
                "rooms": self.rooms,
                "include_leave": false,
                "state": {"types": []},
                "account_data": {"types": []},
                "ephemeral": {"types": []},
                "timeline": {
                    "types": if menus.is_empty() {
                        vec!["m.room.message"]
                    } else {
                        vec!["m.room.message", "m.reaction"]
                    },
                    "limit": if initial { 0 } else { MAX_TIMELINE }
                }
            }
        })
        .to_string();
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("set_presence", "offline");
            query.append_pair("timeout", if initial { "0" } else { POLL_MS });
            query.append_pair("filter", &filter);
            if let Some(since) = since {
                query.append_pair("since", since);
            }
        }
        let response = http::body_json(
            self.client
                .get(url)
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone()),
        )
        .await?;
        let next_batch = response["next_batch"]
            .as_str()
            .filter(|s| valid_cursor(s))
            .ok_or(Error::Payload)?;
        let mut result = MatrixInteractionSync {
            next_batch: next_batch.into(),
            events: vec![],
            limited_rooms: vec![],
        };
        if initial {
            return Ok(result);
        }
        match &response["rooms"]["join"] {
            Value::Null => {}
            Value::Object(joined) => {
                for (room, data) in joined.iter().filter(|(room, _)| self.rooms.contains(*room)) {
                    let timeline = &data["timeline"];
                    if timeline["limited"] == true {
                        result.limited_rooms.push(room.clone());
                    }
                    let events = match &timeline["events"] {
                        Value::Array(events) => events,
                        Value::Null => continue,
                        _ => return Err(Error::Payload),
                    };
                    let mut interactions: Vec<_> = events
                        .iter()
                        .filter_map(|event| {
                            self.message(room, event)
                                .map(MatrixInteraction::Message)
                                .or_else(|| {
                                    self.choice(room, event, menus)
                                        .map(MatrixInteraction::Choice)
                                })
                        })
                        .collect();
                    if !interactions.is_empty() && !self.encrypted(room).await? {
                        result.events.append(&mut interactions);
                    }
                }
            }
            _ => return Err(Error::Payload),
        }
        Ok(result)
    }

    fn message(&self, room: &str, event: &Value) -> Option<Message> {
        if event["type"] != "m.room.message" || !event["unsigned"]["redacted_because"].is_null() {
            return None;
        }
        let sender = id(&event["sender"], '@')?;
        let event_id = id(&event["event_id"], '$')?;
        let content = &event["content"];
        let body = content["body"].as_str()?;
        let attachment = match content["msgtype"].as_str() {
            Some("m.text") => None,
            Some("m.image" | "m.file") => Some(MatrixAttachment::parse(content)?),
            _ => return None,
        };
        let relation = &event["content"]["m.relates_to"];
        let thread = match relation["rel_type"].as_str() {
            Some("m.thread") => Some(id(&relation["event_id"], '$')?.to_owned()),
            None if relation["rel_type"].is_null() => None,
            _ => return None, // edits and unrelated relation types are not new text
        };
        let body = if id(&relation["m.in_reply_to"]["event_id"], '$').is_some() {
            without_reply_fallback(body)
        } else {
            body
        };
        let body = if attachment.is_some()
            && (content["filename"].is_null() || content["filename"].as_str() == Some(body))
        {
            ""
        } else {
            body
        };
        if sender == self.user_id
            || (attachment.is_none() && body.trim().is_empty())
            || body.len() > MAX_TEXT
        {
            return None;
        }
        Some(Message {
            provider: Provider::Matrix,
            event_id: event_id.into(),
            sender_id: sender.into(),
            conversation_id: room.into(),
            thread_id: thread.clone(),
            text: body.into(),
            destination: Box::new(Destination::Matrix {
                connector: self.connector.clone(),
                room: room.into(),
                event: event_id.into(),
                thread,
                attachment,
            }),
        })
    }

    async fn encrypted(&self, room: &str) -> Result<bool, Error> {
        // A successful member-only state read is required; do not treat a
        // transport/proxy error as a missing encryption state event.
        let value = http::body_json(
            self.client
                .get(endpoint(&self.base, &["rooms", room, "state"])?)
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone()),
        )
        .await?;
        let state = value.as_array().ok_or(Error::Payload)?;
        if state.iter().any(|event| event["type"].as_str().is_none()) {
            return Err(Error::Payload);
        }
        Ok(state
            .iter()
            .any(|event| event["type"] == "m.room.encryption"))
    }
}

impl crate::Typing for Matrix {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        let (room, thread) = match to.destination.as_ref() {
            Destination::Matrix {
                connector,
                room,
                thread,
                ..
            } if Arc::ptr_eq(connector, &self.connector) => (room, thread),
            _ => return Err(Error::WrongDestination),
        };
        if thread.is_some() {
            // Matrix has no thread-local typing API. Do not broaden the signal.
            return Ok(crate::TypingOutcome::Unsupported);
        }
        if self.encrypted(room).await? {
            return Err(Error::ProviderRejected);
        }
        http::checked(
            self.client
                .put(endpoint(
                    &self.base,
                    &["rooms", room, "typing", &self.user_id],
                )?)
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                .json(&json!({"typing": true, "timeout": 5000})),
        )
        .await?;
        Ok(crate::TypingOutcome::Sent)
    }
}

impl Reply for Matrix {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        self.send_reply(to, text, None).await
    }

    #[cfg(feature = "formatting")]
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::Matrix {
            return Err(Error::WrongDestination);
        }
        self.send_reply(to, text.plain(), Some(text.body())).await
    }

    fn supports_edits(&self) -> bool {
        true
    }

    async fn edit_formatted(
        &self,
        to: &Message,
        posted: &crate::PostedReply,
        text: &crate::format::FormattedText,
    ) -> Result<(), Error> {
        posted.validate(to)?;
        let room = match to.destination.as_ref() {
            Destination::Matrix {
                connector, room, ..
            } if Arc::ptr_eq(connector, &self.connector) => room,
            _ => return Err(Error::WrongDestination),
        };
        if text.provider() != Provider::Matrix {
            return Err(Error::WrongDestination);
        }
        let event = posted.message_id();
        if !valid_id(event, '$') {
            return Err(Error::Payload);
        }
        check_text(text.plain(), 4000)?;
        check_text(text.body(), 32_768)?;
        // Legacy clients may show the prefixed fallback; modern clients
        // replace the original content without changing its relation/thread.
        let body = json!({
            "msgtype":"m.text",
            "body":format!("* {}", text.plain()),
            "format":"org.matrix.custom.html",
            "formatted_body":format!("* {}", text.body()),
            "m.relates_to":{"rel_type":"m.replace","event_id":event},
            "m.new_content":{
                "msgtype":"m.text",
                "body":text.plain(),
                "format":"org.matrix.custom.html",
                "formatted_body":text.body(),
                "m.mentions":{"user_ids":[],"room":false}
            },
            "m.mentions":{"user_ids":[],"room":false}
        });
        if self.encrypted(room).await? {
            return Err(Error::ProviderRejected);
        }
        let transaction = uuid::Uuid::new_v4().to_string();
        let response = http::body_json(
            self.client
                .put(endpoint(
                    &self.base,
                    &["rooms", room, "send", "m.room.message", &transaction],
                )?)
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                .json(&body),
        )
        .await?;
        id(&response["event_id"], '$').ok_or(Error::Payload)?;
        Ok(())
    }
}

impl Matrix {
    async fn send_reply(
        &self,
        to: &Message,
        text: &str,
        html: Option<&str>,
    ) -> Result<Receipt, Error> {
        let (room, event, thread) = match to.destination.as_ref() {
            Destination::Matrix {
                connector,
                room,
                event,
                thread,
                ..
            } if Arc::ptr_eq(connector, &self.connector) => (room, event, thread),
            _ => return Err(Error::WrongDestination),
        };
        check_text(text, 4000)?;
        // Recheck state before sending. Matrix provides no atomic
        // "send only if unencrypted" operation, so a simultaneous state
        // transition is outside this client's guarantee.
        if self.encrypted(room).await? {
            return Err(Error::ProviderRejected);
        }
        let mut relation = json!({"m.in_reply_to":{"event_id":event}});
        if let Some(root) = thread {
            relation["rel_type"] = json!("m.thread");
            relation["event_id"] = json!(root);
            relation["is_falling_back"] = json!(false);
        }
        let mut body = json!({
            "msgtype":"m.text",
            "body":text,
            "m.relates_to":relation,
            "m.mentions":{"user_ids":[],"room":false}
        });
        if let Some(html) = html {
            check_text(html, 32_768)?;
            body["format"] = json!("org.matrix.custom.html");
            body["formatted_body"] = json!(html);
        }
        let transaction = uuid::Uuid::new_v4().to_string();
        let response = http::body_json(
            self.client
                .put(endpoint(
                    &self.base,
                    &["rooms", room, "send", "m.room.message", &transaction],
                )?)
                .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
                .json(&body),
        )
        .await?;
        let message_id = id(&response["event_id"], '$').ok_or(Error::Payload)?.into();
        Ok(Receipt { message_id })
    }
}

fn endpoint(base: &Url, segments: &[&str]) -> Result<Url, Error> {
    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|_| Error::Configuration)?
        .pop_if_empty()
        .extend(["_matrix", "client", "v3"])
        .extend(segments);
    Ok(url)
}

fn valid_id(s: &str, sigil: char) -> bool {
    s.len() <= 255
        && s.strip_prefix(sigil).is_some_and(|rest| {
            !rest.is_empty()
                && rest.bytes().all(|b| {
                    b.is_ascii_graphic()
                        && (sigil == '$' || !matches!(b, b'/' | b'\\' | b'?' | b'#'))
                })
        })
}

fn id(value: &Value, sigil: char) -> Option<&str> {
    value.as_str().filter(|s| valid_id(s, sigil))
}

fn valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty() && cursor.len() <= 4096 && !cursor.chars().any(char::is_control)
}

fn without_reply_fallback(body: &str) -> &str {
    // Legacy fallback begins with the quoted Matrix sender, not just a
    // generic quote. Preserve a modern reply whose real body begins "> ".
    let quote = body
        .strip_prefix("> <@")
        .or_else(|| body.strip_prefix("> * <@"));
    if !quote
        .and_then(|q| q.lines().next())
        .and_then(|line| line.split_once('>'))
        .is_some_and(|(sender, _)| {
            sender
                .split_once(':')
                .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
        })
    {
        return body;
    }
    let mut remaining = body;
    while remaining.starts_with("> ") {
        let Some((_, rest)) = remaining.split_once('\n') else {
            return body;
        };
        remaining = rest;
    }
    if remaining.len() == body.len() {
        return body;
    }
    remaining
        .strip_prefix('\n')
        .or_else(|| remaining.strip_prefix("\r\n"))
        .unwrap_or(body)
}

#[cfg(test)]
#[path = "../tests/unit/matrix.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/connector_fixtures/matrix_tool.rs"]
mod connector_tool_contract;

#[cfg(test)]
mod rich_reply_tests {
    use super::strip_rich_reply_fallback;

    #[test]
    fn only_an_explicit_rich_reply_loses_its_compatibility_quote() {
        let reply = "> <@sender:example.org> Quote\n> Second line\n\nActual reply\n\n> user quote";
        assert_eq!(
            strip_rich_reply_fallback(reply, true, true),
            "Actual reply\n\n> user quote"
        );
        assert_eq!(strip_rich_reply_fallback(reply, true, false), reply);
        assert_eq!(strip_rich_reply_fallback(reply, false, true), reply);
        let missing_separator = "> Quote\nSecond line";
        assert_eq!(
            strip_rich_reply_fallback(missing_separator, true, true),
            missing_separator
        );
    }
}
