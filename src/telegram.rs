//! Telegram Bot API polling and plain-text replies.
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
use reqwest::Client;
use serde_json::{Value, json};
use std::time::Duration;

mod commands;
mod deferred;
mod media;
mod reactions;
pub use commands::TelegramCommandScope;
pub(crate) use media::TelegramAttachment;
pub use reactions::{
    TelegramApprovalBatch, TelegramApprovalDecision, TelegramApprovalReaction,
    TelegramPendingReactionApproval,
};

pub struct Telegram {
    client: Client,
    origin: String,
    token: String,
    bot_id: String,
}

#[derive(Debug)]
pub struct Batch {
    pub messages: Vec<Message>,
    /// Persist this only after your app has safely handled this batch. When
    /// no events were returned, keep using the previous offset.
    pub next_offset: Option<i64>,
}

impl Telegram {
    /// Connect to Telegram's official HTTPS API. Does not send a request.
    pub fn new(token: impl Into<String>) -> Result<Self, Error> {
        let token = token.into();
        let (id, secret) = token.split_once(':').ok_or(Error::Configuration)?;
        if id.len() > 20
            || id.parse::<u64>().ok().filter(|id| *id > 0).is_none()
            || secret.is_empty()
            || secret.len() > 128
            || !secret
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Err(Error::Configuration);
        }
        let bot_id = id.to_owned();
        Ok(Self {
            client: http::client(Duration::from_secs(45))?,
            origin: "https://api.telegram.org".into(),
            token,
            bot_id,
        })
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{}", self.origin, self.token, method)
    }

    /// Long-poll for ordinary messages. Do not run multiple pollers for the
    /// same bot or combine polling with an active webhook.
    pub async fn poll(&self, offset: Option<i64>, wait_seconds: u8) -> Result<Batch, Error> {
        let payload = self
            .poll_updates(offset, wait_seconds, &["message"])
            .await?;
        let events = payload["result"].as_array().ok_or(Error::Payload)?;
        let mut batch = Batch {
            messages: vec![],
            next_offset: None,
        };
        for update in events {
            let update_id = update["update_id"]
                .as_i64()
                .filter(|id| *id >= 0)
                .ok_or(Error::Payload)?;
            let next = update_id.checked_add(1).ok_or(Error::Payload)?;
            batch.next_offset = Some(
                batch
                    .next_offset
                    .map_or(next, |previous| previous.max(next)),
            );
            if let Some(message) = self.message(update_id, &update["message"])? {
                batch.messages.push(message);
            }
        }
        Ok(batch)
    }

    async fn poll_updates(
        &self,
        offset: Option<i64>,
        wait_seconds: u8,
        allowed_updates: &[&str],
    ) -> Result<Value, Error> {
        if wait_seconds > 30 || offset.is_some_and(|offset| offset < 0) {
            return Err(Error::Configuration);
        }
        let mut body = json!({"timeout":wait_seconds,"allowed_updates":allowed_updates});
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        http::json(self.client.post(self.url("getUpdates")).json(&body)).await
    }

    fn message(&self, update_id: i64, message: &Value) -> Result<Option<Message>, Error> {
        if message["from"]["is_bot"] != false
            || !message["sender_chat"].is_null()
            || !message["direct_messages_topic"].is_null()
            || message["is_automatic_forward"] == true
        {
            return Ok(None);
        }
        let attachment = TelegramAttachment::from_message(message);
        let text = message["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                attachment
                    .as_ref()
                    .and_then(|_| message["caption"].as_str())
            })
            .unwrap_or_default();
        if text.trim().is_empty() && attachment.is_none() {
            return Ok(None);
        }
        let chat = message["chat"]["id"]
            .as_i64()
            .filter(|id| *id != 0)
            .ok_or(Error::Payload)?;
        let msg = message["message_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        let sender = message["from"]["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        let topic = if message["is_topic_message"] == true {
            Some(
                message["message_thread_id"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or(Error::Payload)?,
            )
        } else {
            None
        };
        Ok(Some(Message {
            provider: Provider::Telegram,
            event_id: update_id.to_string(),
            sender_id: sender.to_string(),
            conversation_id: chat.to_string(),
            thread_id: topic.map(|id| id.to_string()),
            text: text.into(),
            destination: Box::new(Destination::Telegram {
                bot: self.bot_id.clone(),
                chat,
                message: msg,
                topic,
                attachment,
            }),
        }))
    }
}

impl crate::Typing for Telegram {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        let (chat, topic) = match to.destination.as_ref() {
            Destination::Telegram {
                bot, chat, topic, ..
            } if bot == &self.bot_id => (chat, topic),
            _ => return Err(Error::WrongDestination),
        };
        let mut body = json!({"chat_id": chat, "action": "typing"});
        if let Some(topic) = topic {
            body["message_thread_id"] = json!(topic);
        }
        let result = http::json(self.client.post(self.url("sendChatAction")).json(&body)).await?;
        if result["result"] != true {
            return Err(Error::ProviderRejected);
        }
        Ok(crate::TypingOutcome::Sent)
    }
}

impl Reply for Telegram {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        let (chat, message, topic) = self.reply_destination(to)?;
        self.send_reply(chat, message, topic, text, false).await
    }

    #[cfg(feature = "formatting")]
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        let (chat, message, topic) = self.reply_destination(to)?;
        if text.provider() != Provider::Telegram {
            return Err(Error::WrongDestination);
        }
        check_text(text.plain(), 4096)?;
        self.send_reply(chat, message, topic, text.body(), true)
            .await
    }

    #[cfg(feature = "formatting")]
    fn supports_edits(&self) -> bool {
        true
    }

    #[cfg(feature = "formatting")]
    async fn edit_formatted(
        &self,
        to: &Message,
        posted: &crate::PostedReply,
        text: &crate::format::FormattedText,
    ) -> Result<(), Error> {
        posted.validate(to)?;
        let (chat, incoming_id, _) = self.reply_destination(to)?;
        if text.provider() != Provider::Telegram {
            return Err(Error::WrongDestination);
        }
        let message_id = posted
            .message_id()
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && *id != incoming_id)
            .ok_or(Error::Payload)?;
        check_text(text.plain(), 4096)?;
        check_text(text.body(), 32_768)?;
        let body = json!({
            "chat_id": chat,
            "message_id": message_id,
            "text": text.body(),
            "parse_mode": "HTML",
            "link_preview_options": {"is_disabled": true}
        });
        // The chat and message ID point to the existing forum message; the
        // edit API does not take a thread ID or change reply relationships.
        let value = http::json(self.client.post(self.url("editMessageText")).json(&body)).await?;
        if value["result"]["message_id"].as_i64() != Some(message_id)
            || value["result"]["chat"]["id"].as_i64() != Some(chat)
        {
            return Err(Error::Payload);
        }
        Ok(())
    }
}

impl Telegram {
    fn reply_destination(&self, to: &Message) -> Result<(i64, i64, Option<i64>), Error> {
        match to.destination.as_ref() {
            Destination::Telegram {
                bot,
                chat,
                message,
                topic,
                ..
            } if bot == &self.bot_id => Ok((*chat, *message, *topic)),
            _ => Err(Error::WrongDestination),
        }
    }

    async fn send_reply(
        &self,
        chat: i64,
        message: i64,
        topic: Option<i64>,
        text: &str,
        html: bool,
    ) -> Result<Receipt, Error> {
        // Telegram counts characters after entity parsing, so allow bounded
        // markup expansion after the plain version has been checked.
        check_text(text, if html { 32_768 } else { 4096 })?;
        let mut body = json!({
            "chat_id":chat, "text":text,
            "reply_parameters":{"message_id":message,"allow_sending_without_reply":false},
            "link_preview_options":{"is_disabled":true}
        });
        if let Some(topic) = topic {
            body["message_thread_id"] = json!(topic);
        }
        if html {
            body["parse_mode"] = json!("HTML");
        }
        let value = http::json(self.client.post(self.url("sendMessage")).json(&body)).await?;
        let id = value["result"]["message_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or(Error::Payload)?;
        Ok(Receipt {
            message_id: id.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::server;

    #[tokio::test]
    async fn poll_and_reply_keep_topic_and_message_and_advance_ignored_updates() {
        let updates = json!({"ok":true,"result":[
            {"update_id":71,"message":{"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
                "message_id":11,"is_topic_message":true,"message_thread_id":8,"text":"ping"}},
            {"update_id":72,"message":{"chat":{"id":-1005},"from":{"id":10,"is_bot":true},
                "message_id":12,"text":"ignore me"}}
        ]});
        let (url, calls) = server(vec![
            (200, "", updates.to_string()),
            (
                200,
                "",
                json!({"ok":true,"result":{"message_id":13}}).to_string(),
            ),
        ]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = url;
        let batch = bot.poll(Some(71), 1).await.unwrap();
        assert_eq!(batch.next_offset, Some(73));
        assert_eq!(batch.messages.len(), 1);
        let incoming = &batch.messages[0];
        assert_eq!(incoming.thread_id(), Some("8"));
        assert_eq!(incoming.sender_id(), "92");
        assert_eq!(incoming.text(), "ping");
        let another = Telegram::new("11:fixture").unwrap();
        assert_eq!(
            another.reply(incoming, "blocked").await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            bot.reply(incoming, &"😀".repeat(2050)).await,
            Err(Error::TextLimit)
        );
        assert_eq!(
            bot.reply(incoming, "plain <text>")
                .await
                .unwrap()
                .message_id,
            "13"
        );
        let poll = calls.recv().unwrap();
        assert!(poll.request.starts_with("POST /bot10:fixture/getUpdates "));
        assert!(
            !poll
                .headers
                .iter()
                .any(|line| line.to_ascii_lowercase().starts_with("authorization:"))
        );
        assert_eq!(poll.body["offset"], 71);
        assert_eq!(poll.body["allowed_updates"], json!(["message"]));
        let reply = calls.recv().unwrap();
        assert!(
            reply
                .request
                .starts_with("POST /bot10:fixture/sendMessage ")
        );
        assert_eq!(reply.body["chat_id"], -1005);
        assert_eq!(reply.body["message_thread_id"], 8);
        assert_eq!(reply.body["reply_parameters"]["message_id"], 11);
        assert_eq!(
            reply.body["reply_parameters"]["allow_sending_without_reply"],
            false
        );
        assert!(reply.body.get("parse_mode").is_none());
        assert_eq!(reply.body["text"], "plain <text>");
    }

    #[tokio::test]
    async fn generic_response_uses_safe_html_and_keeps_the_forum_topic() {
        use crate::Chat;
        let (origin, calls) = server(vec![(
            200,
            "",
            json!({"ok":true,"result":{"message_id":14}}).to_string(),
        )]);
        let mut telegram = Telegram::new("10:fixture").unwrap();
        telegram.origin = origin;
        let message = telegram
            .message(
                71,
                &json!({"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
            "message_id":11,"is_topic_message":true,"message_thread_id":8,"text":"ping"}),
            )
            .unwrap()
            .unwrap();
        telegram
            .respond(&message, "**Ready** `BUILD_OK` & <b>raw</b>")
            .await
            .unwrap();
        let call = calls.recv().unwrap();
        assert_eq!(call.body["chat_id"], -1005);
        assert_eq!(call.body["message_thread_id"], 8);
        assert_eq!(call.body["reply_parameters"]["message_id"], 11);
        assert_eq!(call.body["parse_mode"], "HTML");
        let text = call.body["text"].as_str().unwrap();
        assert!(text.starts_with("<b>Ready</b> <code>BUILD_OK</code>"));
        assert!(text.contains("&lt;b&gt;raw&lt;/b&gt;"));
    }

    const FIXTURE_KEY: [u8; 32] = [78; 32];

    #[tokio::test]
    async fn persisted_reply_survives_process_restart_and_keeps_exact_route() {
        use std::{io::Write, process::Command, time::SystemTime};

        let (url, calls) =
            server(vec![
            (200, "", json!({"ok":true,"result":[
                {"update_id":71,"message":{"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
                    "message_id":11,"is_topic_message":true,"message_thread_id":8,
                    "text":"private fixture message"}}
            ]}).to_string()),
            (200, "", json!({"ok":true,"result":{"message_id":14}}).to_string()),
            (200, "", json!({"ok":true,"result":{"message_id":15}}).to_string()),
        ]);
        let mut bot = Telegram::new("10:fixture-token").unwrap();
        bot.origin = url.clone();
        let batch = bot.poll(None, 0).await.unwrap();
        let event = &batch.messages[0];
        let sealed = bot.seal_reply(event, &FIXTURE_KEY).unwrap();
        // No requests are made for invalid handles, even with a real fixture
        // listening. Only the worker’s two deliberate fixture sends go out.
        assert!(!sealed.contains("fixture-token") && !sealed.contains(event.text()));
        let mut other = Telegram::new("20:other-token").unwrap();
        other.origin = url.clone();
        assert_eq!(
            other.seal_reply(event, &FIXTURE_KEY),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            other.reply_to_sealed(&sealed, &FIXTURE_KEY, "pong").await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            bot.reply_to_sealed(&sealed, &[3; 32], "pong").await,
            Err(Error::Authentication)
        );
        assert_eq!(
            bot.reply_to_sealed(&sealed.replace("-1005", "-1006"), &FIXTURE_KEY, "pong")
                .await,
            Err(Error::Authentication)
        );
        assert_eq!(
            bot.reply_to_sealed(&"x".repeat(1024), &FIXTURE_KEY, "pong")
                .await,
            Err(Error::Authentication)
        );

        drop(batch);
        drop(bot);
        let path = std::env::temp_dir().join(format!(
            "soulsteads-chat-deferred-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .unwrap();
        file.write_all(sealed.as_bytes()).unwrap();
        file.sync_all().unwrap();
        drop(file);
        for mode in ["plain", "formatted"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "telegram::tests::deferred_fixture_worker",
                ])
                .env("CHAT_TEST_REPLY_FILE", &path)
                .env("CHAT_TEST_REPLY_ORIGIN", &url)
                .env("CHAT_TEST_REPLY_MODE", mode)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
        std::fs::remove_file(&path).unwrap();

        assert!(calls.recv().unwrap().request.contains("getUpdates"));
        let sent = calls.recv().unwrap();
        assert!(
            sent.request
                .starts_with("POST /bot10:rotated-token/sendMessage ")
        );
        assert_eq!(
            sent.body,
            json!({
                "chat_id":-1005, "message_thread_id":8, "text":"pong after restart",
                "reply_parameters":{"message_id":11,"allow_sending_without_reply":false},
                "link_preview_options":{"is_disabled":true}
            })
        );
        let rich = calls.recv().unwrap();
        assert!(
            rich.request
                .starts_with("POST /bot10:rotated-token/sendMessage ")
        );
        assert_eq!(
            rich.body,
            json!({
                "chat_id":-1005, "message_thread_id":8,
                "text":"<b>Ready</b> <code>BUILD_OK</code> &amp; &lt;b&gt;raw&lt;/b&gt;",
                "parse_mode":"HTML",
                "reply_parameters":{"message_id":11,"allow_sending_without_reply":false},
                "link_preview_options":{"is_disabled":true}
            })
        );
        assert!(calls.try_recv().is_err());
    }

    #[tokio::test]
    #[ignore = "helper run by the restart integration test"]
    async fn deferred_fixture_worker() {
        let path = std::env::var_os("CHAT_TEST_REPLY_FILE").expect("restart test must set file");
        let origin = std::env::var("CHAT_TEST_REPLY_ORIGIN").expect("restart test must set origin");
        assert!(origin.starts_with("http://127.0.0.1:"));
        let sealed = std::fs::read_to_string(path).unwrap();
        let mut fresh = Telegram::new("10:rotated-token").unwrap();
        fresh.origin = origin;
        match std::env::var("CHAT_TEST_REPLY_MODE").unwrap().as_str() {
            "plain" => assert_eq!(
                fresh
                    .reply_to_sealed(&sealed, &FIXTURE_KEY, "pong after restart")
                    .await
                    .unwrap()
                    .message_id,
                "14"
            ),
            "formatted" => assert_eq!(
                fresh
                    .respond_to_sealed(&sealed, &FIXTURE_KEY, "**Ready** `BUILD_OK` & <b>raw</b>")
                    .await
                    .unwrap()
                    .message_id,
                "15"
            ),
            _ => panic!("unknown fixture mode"),
        }
    }

    #[tokio::test]
    async fn does_not_retry_or_expose_token_in_rate_limit_and_redirect_errors() {
        let (url, calls) = server(vec![
            (429, "Retry-After: 7\r\n", "{}".into()),
            (
                302,
                "Location: https://invalid.example/credential\r\n",
                "{}".into(),
            ),
        ]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = url;
        assert_eq!(
            bot.poll(None, 1).await.unwrap_err(),
            Error::RateLimited {
                retry_after_seconds: Some(7)
            }
        );
        let error = bot.poll(None, 1).await.unwrap_err();
        assert_eq!(error, Error::Rejected(302));
        assert!(!format!("{error:?} {error}").contains("fixture"));
        assert_eq!(calls.iter().count(), 2);
    }

    #[tokio::test]
    async fn typing_targets_original_topic_and_does_not_retry_on_throttle() {
        use crate::{Typing, TypingOutcome};
        let (url, calls) = server(vec![
            (200, "", json!({"ok":true,"result":true}).to_string()),
            (429, "Retry-After: 7\r\n", "{}".into()),
        ]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = url.clone();
        let mut other = Telegram::new("20:fixture").unwrap();
        other.origin = url;
        let event = bot
            .message(
                1,
                &json!({"chat":{"id":-1005},"from":{"id":92,"is_bot":false},
            "message_id":11,"is_topic_message":true,"message_thread_id":8,"text":"ping"}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(other.typing(&event).await, Err(Error::WrongDestination));
        assert_eq!(bot.typing(&event).await, Ok(TypingOutcome::Sent));
        let plain = bot
            .message(
                2,
                &json!({"chat":{"id":92},"from":{"id":92,"is_bot":false},
            "message_id":12,"text":"ping"}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            bot.typing(&plain).await,
            Err(Error::RateLimited {
                retry_after_seconds: Some(7)
            })
        );
        let first = calls.recv().unwrap();
        assert!(
            first
                .request
                .starts_with("POST /bot10:fixture/sendChatAction ")
        );
        assert_eq!(
            first.body,
            json!({"chat_id": -1005,"action":"typing","message_thread_id":8})
        );
        let second = calls.recv().unwrap();
        assert_eq!(second.body, json!({"chat_id": 92,"action":"typing"}));
        assert!(calls.try_recv().is_err());
    }

    #[tokio::test]
    async fn edits_only_the_posted_telegram_reply_without_reposting() {
        let (origin, calls) = server(vec![
            (
                200,
                "",
                json!({"ok":true,"result":{"message_id":13,"chat":{"id":-1005}}}).to_string(),
            ),
            (429, "Retry-After: 7\r\n", "{}".into()),
        ]);
        let mut bot = Telegram::new("10:fixture").unwrap();
        bot.origin = origin.clone();
        let mut other_bot = Telegram::new("20:fixture").unwrap();
        other_bot.origin = origin;
        let source = |chat, topic| {
            json!({
                "chat":{"id":chat}, "from":{"id":92,"is_bot":false},
                "message_id":11,"is_topic_message":true,"message_thread_id":topic,"text":"ping"
            })
        };
        let to = bot.message(71, &source(-1005, 8)).unwrap().unwrap();
        let wrong_topic = bot.message(72, &source(-1005, 9)).unwrap().unwrap();
        let other_chat = bot.message(73, &source(-1006, 8)).unwrap().unwrap();
        let posted = crate::PostedReply::new(
            &to,
            Receipt {
                message_id: "13".into(),
            },
        );
        let text = crate::format::render(Provider::Telegram, "**Complete** `BUILD_OK`");
        assert!(bot.supports_edits());
        for wrong in [&wrong_topic, &other_chat] {
            assert_eq!(
                bot.edit_formatted(wrong, &posted, &text).await,
                Err(Error::WrongDestination)
            );
        }
        assert_eq!(
            other_bot.edit_formatted(&to, &posted, &text).await,
            Err(Error::WrongDestination)
        );
        let formatted_for_slack = crate::format::render(Provider::Slack, "wrong");
        assert_eq!(
            bot.edit_formatted(&to, &posted, &formatted_for_slack).await,
            Err(Error::WrongDestination)
        );
        bot.edit_formatted(&to, &posted, &text).await.unwrap();
        assert_eq!(
            bot.edit_formatted(&to, &posted, &text).await,
            Err(Error::RateLimited {
                retry_after_seconds: Some(7)
            })
        );
        for call in calls.iter() {
            assert!(
                call.request
                    .starts_with("POST /bot10:fixture/editMessageText ")
            );
            assert_eq!(
                call.body,
                json!({
                    "chat_id": -1005, "message_id": 13,
                    "text": "<b>Complete</b> <code>BUILD_OK</code>", "parse_mode":"HTML",
                    "link_preview_options":{"is_disabled":true}
                })
            );
        }
    }
}
