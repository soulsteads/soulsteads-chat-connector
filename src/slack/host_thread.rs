//! Slack message shortcuts and explicitly linked thread commands.
//!
//! Ordinary slash payloads do not identify a thread. Require the caller's
//! own workspace and channel in a pasted permalink and verify it through
//! Slack's configured API. Never fetch the pasted URL.
use super::{Error, SlackWebApi, field, slack_host_id, slack_host_timestamp};
use serde_json::Value;
use url::Url;

/// Coordinates from a verified Socket Mode message shortcut or slash command.
/// The host must still authorize this user and channel, recognize the command,
/// deduplicate the trigger, and bind any operation to its live session.
pub struct SlackThreadCommand {
    /// A shortcut callback ID or slash command including its leading slash.
    pub command: String,
    pub user: String,
    pub channel: String,
    /// Candidate thread for a slash command. Verify it after acknowledgment
    /// through the acknowledged delivery before applying any control.
    pub thread: String,
    /// Short-lived replay identity. Never log or show it to users.
    pub trigger: String,
    /// True only for an action chosen on a particular Slack message.
    pub shortcut: bool,
    pub(super) link: Option<SlackThreadLink>,
}

#[derive(Debug, PartialEq, Eq)]
struct PermalinkCoordinates {
    message: String,
    root: String,
}

pub(super) struct SlackThreadLink {
    domain: String,
    channel: String,
    coordinates: PermalinkCoordinates,
}

impl SlackThreadLink {
    pub(super) async fn verify(&self, api: &SlackWebApi<'_>) -> Result<(), Error> {
        let response = api
            .message_permalink(&self.channel, &self.coordinates.message)
            .await?;
        let confirmed = field(&response, "permalink")
            .and_then(|link| permalink_coordinates(link, &self.domain, &self.channel));
        if response["channel"] != self.channel || confirmed.as_ref() != Some(&self.coordinates) {
            return Err(Error::Protocol(
                "Slack could not verify the linked message and thread",
            ));
        }
        Ok(())
    }
}

fn permalink_coordinates(text: &str, domain: &str, channel: &str) -> Option<PermalinkCoordinates> {
    let text = text.trim();
    let link = text
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(text);
    if link.len() > 1024
        || link.contains(['\\', '<', '>', '|', '@'])
        || link.chars().any(|c| c.is_whitespace() || c.is_control())
        || domain.is_empty()
        || domain.len() > 63
        || !domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let url = Url::parse(link).ok()?;
    let prefix = format!("https://{domain}.slack.com/archives/{channel}/p");
    let raw_stamp = link.strip_prefix(&prefix)?.split('?').next()?;
    if url.fragment().is_some()
        || raw_stamp.len() != 16
        || !raw_stamp.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (seconds, micros) = raw_stamp.split_at(10);
    let mut root = None;
    let mut checked_channel = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "thread_ts" if root.is_none() && slack_host_timestamp(&value) => {
                root = Some(value.into_owned())
            }
            "cid" if !checked_channel && value == channel => checked_channel = true,
            _ => return None,
        }
    }
    let message = format!("{seconds}.{micros}");
    Some(PermalinkCoordinates {
        root: root.unwrap_or_else(|| message.clone()),
        message,
    })
}

pub(super) fn decode(
    team: &str,
    app: &str,
    bot: &str,
    envelope: &Value,
    accepted_slash: bool,
) -> Option<SlackThreadCommand> {
    let body = &envelope["payload"];
    if body["api_app_id"] != app
        || body
            .get("is_enterprise_install")
            .is_some_and(|v| v != false && v != "false")
        || body
            .get("is_ext_shared_channel")
            .is_some_and(|v| v != false && v != "false")
    {
        return None;
    }
    let trigger = field(body, "trigger_id")?;
    if trigger.len() > 256 || !trigger.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let (command, user, channel, thread, link) = match envelope["type"].as_str()? {
        "interactive" if body["type"] == "message_action" && body["team"]["id"] == team => {
            let message = &body["message"];
            let ts = field(body, "message_ts")?;
            if !slack_host_timestamp(ts)
                || field(message, "ts")? != ts
                || body["channel"]
                    .get("is_ext_shared")
                    .is_some_and(|v| v != false)
                || message["hidden"] == true
                || body.get("thread_ts").is_some()
                || body.get("thread_id").is_some()
            {
                return None;
            }
            let channel = field(&body["channel"], "id")?;
            let user = field(&body["user"], "id")?;
            if message.get("channel").is_some_and(|c| c != channel)
                || body["user"].get("team_id").is_some_and(|id| id != team)
            {
                return None;
            }
            let root = match message.get("thread_ts") {
                None => ts,
                Some(value) => value.as_str().filter(|ts| slack_host_timestamp(ts))?,
            };
            (
                field(body, "callback_id")?,
                user,
                channel,
                root.to_owned(),
                None,
            )
        }
        "slash_commands" if accepted_slash && body["team_id"] == team => {
            let channel = field(body, "channel_id")?;
            let domain = field(body, "team_domain")?;
            let coordinates = permalink_coordinates(field(body, "text")?, domain, channel)?;
            (
                field(body, "command")?,
                field(body, "user_id")?,
                channel,
                coordinates.root.clone(),
                Some(SlackThreadLink {
                    domain: domain.to_owned(),
                    channel: channel.to_owned(),
                    coordinates,
                }),
            )
        }
        _ => return None,
    };
    if !slack_host_id(user)
        || user == bot
        || !slack_host_id(channel)
        || command.len() > 255
        || !command.bytes().all(|c| c.is_ascii_graphic())
    {
        return None;
    }
    Some(SlackThreadCommand {
        command: command.into(),
        user: user.into(),
        channel: channel.into(),
        thread,
        trigger: trigger.into(),
        shortcut: link.is_none(),
        link,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn permalink_is_bound_to_one_workspace_and_channel() {
        let parse = |s: &str| permalink_coordinates(s, "example", "C123");
        let link = "https://example.slack.com/archives/C123/p1740000001000012";
        assert_eq!(
            parse(link),
            Some(PermalinkCoordinates {
                message: "1740000001.000012".into(),
                root: "1740000001.000012".into(),
            })
        );
        assert_eq!(
            parse(&format!("<{link}?thread_ts=1740000000.000001&cid=C123>")),
            Some(PermalinkCoordinates {
                message: "1740000001.000012".into(),
                root: "1740000000.000001".into(),
            })
        );
        for wrong in [
            link.replace("example.", "other."),
            link.replace("C123", "C456"),
            link.replace("p174", "p17."),
            link.replace("https:", "http:"),
            format!("{link}?cid=C456"),
            format!("{link}?thread_ts=1.000001&thread_ts=1.000001"),
            format!("{link}?thread_ts=1.2"),
            format!("{link}#other"),
            format!("{link}?other=secret"),
            format!("{link} extra"),
            format!("<{link}|shown>"),
        ] {
            assert!(parse(&wrong).is_none());
        }
    }

    #[tokio::test]
    async fn permalink_lookup_requires_the_original_message_channel_workspace_and_root() {
        use axum::{Json, Router, extract::Query, http::HeaderMap, routing::get};
        use std::{
            collections::BTreeMap,
            sync::{
                Arc,
                atomic::{AtomicUsize, Ordering},
            },
        };
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let requests = count.clone();
        let router = Router::new().route("/api/chat.getPermalink", get(
            move |Query(query): Query<BTreeMap<String, String>>, headers: HeaderMap| {
                let index = requests.fetch_add(1, Ordering::Relaxed);
                async move {
                    assert_eq!(headers["authorization"], "Bearer fixture-bot");
                    assert_eq!(query["channel"], "C123");
                    assert_eq!(query["message_ts"], "1740000001.000012");
                    let (channel, link) = [
                        ("C123", "https://example.slack.com/archives/C123/p1740000001000012?thread_ts=1740000000.000001&cid=C123"),
                        ("C123", "https://example.slack.com/archives/C123/p1740000001000012?thread_ts=1740000000.000002&cid=C123"),
                        ("C456", "https://example.slack.com/archives/C123/p1740000001000012?thread_ts=1740000000.000001&cid=C123"),
                        ("C123", "https://other.slack.com/archives/C123/p1740000001000012?thread_ts=1740000000.000001&cid=C123"),
                        ("C123", "https://example.slack.com/archives/C123/p1740000001000013?thread_ts=1740000000.000001&cid=C123"),
                    ][index];
                    Json(json!({"ok":true,"channel":channel,"permalink":link}))
                }
            },
        ));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let api = SlackWebApi::new(&base, "fixture-bot").unwrap();
        let link = SlackThreadLink {
            domain: "example".into(),
            channel: "C123".into(),
            coordinates: PermalinkCoordinates {
                message: "1740000001.000012".into(),
                root: "1740000000.000001".into(),
            },
        };
        for expected in [true, false, false, false, false] {
            assert_eq!(link.verify(&api).await.is_ok(), expected);
        }
        assert_eq!(count.load(Ordering::Relaxed), 5);
        server.abort();
    }

    #[test]
    fn message_shortcut_uses_the_root_and_rejects_conflicting_coordinates() {
        let mut envelope = json!({"type":"interactive","payload":{
            "type":"message_action","api_app_id":"A1","callback_id":"settings","team":{"id":"T1"},
            "channel":{"id":"C1"},"user":{"id":"U1"},"message_ts":"1740000001.100000",
            "trigger_id":"trigger.1","message":{"ts":"1740000001.100000"}
        }});
        let parse = |v: &Value| decode("T1", "A1", "UBOT", v, false);
        let top = parse(&envelope).unwrap();
        assert!(top.shortcut);
        assert_eq!(top.thread, "1740000001.100000");
        envelope["payload"]["message"]["thread_ts"] = json!("1740000000.100000");
        assert_eq!(parse(&envelope).unwrap().thread, "1740000000.100000");
        for (path, value) in [
            ("team", json!({"id":"T2"})),
            ("api_app_id", json!("A2")),
            ("user", json!({"id":"UBOT"})),
            ("is_ext_shared_channel", json!(true)),
            ("is_enterprise_install", json!(true)),
            ("channel", json!({"id": "C1", "is_ext_shared": true})),
            ("user", json!({"id":"U1","team_id":"T2"})),
            ("thread_id", json!("unexpected")),
            ("message_ts", json!("1740000001.100001")),
            ("trigger_id", json!("")),
            (
                "message",
                json!({"ts":"1740000001.100000","thread_ts":"invalid"}),
            ),
            ("message", json!({"ts":"1740000001.100000","channel":"C2"})),
        ] {
            let mut bad = envelope.clone();
            bad["payload"][path] = value;
            assert!(parse(&bad).is_none(), "{path}");
        }
    }

    #[test]
    fn linked_slash_requires_an_accepted_envelope_and_the_exact_app() {
        let mut envelope = json!({"type":"slash_commands","payload":{
            "team_id":"T1","api_app_id":"A1","team_domain":"example","channel_id":"C123","user_id":"U1",
            "command":"/settings","trigger_id":"trigger.1","text":"https://example.slack.com/archives/C123/p1740000001000012"
        }});
        assert!(decode("T1", "A1", "UBOT", &envelope, false).is_none());
        assert!(decode("T1", "A2", "UBOT", &envelope, true).is_none());
        let route = decode("T1", "A1", "UBOT", &envelope, true).unwrap();
        assert!(!route.shortcut);
        assert_eq!(route.thread, "1740000001.000012");
        envelope["payload"]["text"] = json!("");
        assert!(decode("T1", "A1", "UBOT", &envelope, true).is_none());
    }
}
