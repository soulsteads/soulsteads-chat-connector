//! Official WhatsApp Business Cloud API, using Meta's signed Webhooks.
mod approvals;
pub use approvals::{WhatsAppApprovalDecision, WhatsAppApprovalMenu, WhatsAppApprovalSelection};
mod media;
mod quick_replies;
pub(crate) use media::WhatsAppAttachment;
pub use quick_replies::{
    WhatsAppListMenu, WhatsAppListRow, WhatsAppListSelection, WhatsAppQuickReplyButton,
    WhatsAppQuickReplyMenu, WhatsAppQuickReplySelection,
};

use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text, http};
use hmac::{Hmac, Mac};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{collections::HashSet, time::Duration};

const GRAPH_API: &str = "https://graph.facebook.com/v26.0";
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_CHALLENGE: usize = 256;
type Signature = Hmac<Sha256>;

pub struct WhatsApp {
    client: reqwest::Client,
    authorization: HeaderValue,
    app_secret: String,
    verify_tag: [u8; 32],
    account: String,
    phone: String,
    origin: String,
}

impl WhatsApp {
    /// Configure one WhatsApp Business Account and business phone number.
    /// The account and phone are numeric Graph IDs, not phone numbers.
    pub fn new(
        access_token: impl AsRef<str>,
        app_secret: impl Into<String>,
        verify_token: impl AsRef<str>,
        business_account_id: impl Into<String>,
        phone_number_id: impl Into<String>,
    ) -> Result<Self, Error> {
        let token = access_token.as_ref();
        let verify_token = verify_token.as_ref();
        let app_secret = app_secret.into();
        let account = business_account_id.into();
        let phone = phone_number_id.into();
        if !credential(token)
            || !credential(&app_secret)
            || !credential(verify_token)
            || !numeric_id(&account)
            || !numeric_id(&phone)
        {
            return Err(Error::Configuration);
        }
        let mut authorization =
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Configuration)?;
        authorization.set_sensitive(true);
        let mut verifier = verifier(&app_secret);
        verifier.update(verify_token.as_bytes());
        let verify_tag = verifier.finalize().into_bytes().into();
        Ok(Self {
            client: http::client(Duration::from_secs(15))?,
            authorization,
            app_secret,
            verify_tag,
            account,
            phone,
            origin: GRAPH_API.into(),
        })
    }

    /// Verify decoded GET parameters and return the exact body to echo.
    /// Compare a fixed-length tag instead of comparing the tokens directly.
    pub fn challenge<'a>(
        &self,
        mode: &str,
        token: &str,
        challenge: &'a str,
    ) -> Result<&'a str, Error> {
        if mode != "subscribe" || !credential(token) {
            return Err(Error::Authentication);
        }
        let mut candidate = verifier(&self.app_secret);
        candidate.update(token.as_bytes());
        candidate
            .verify_slice(&self.verify_tag)
            .map_err(|_| Error::Authentication)?;
        if challenge.is_empty()
            || challenge.len() > MAX_CHALLENGE
            || !challenge.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(Error::Payload);
        }
        Ok(challenge)
    }

    /// Authenticate the exact raw POST body with X-Hub-Signature-256 before
    /// parsing. An authenticated delivery can contain zero or many messages.
    /// Persist event IDs yourself to deduplicate across deliveries/restarts.
    pub fn events(&self, header: &str, body: &[u8]) -> Result<Vec<Message>, Error> {
        let payload = self.verified_payload(header, body)?;
        let mut seen = HashSet::new();
        let mut events = Vec::new();
        for item in self.scoped_items(&payload) {
            let (Some(contact), Some(message), Some((text, attachment))) = (
                sender(item),
                item["id"].as_str().filter(|s| message_id(s)),
                media::parse(item),
            ) else {
                continue;
            };
            if !seen.insert(message) {
                continue;
            }
            events.push(Message {
                provider: Provider::WhatsApp,
                event_id: message.into(),
                sender_id: contact.into(),
                conversation_id: contact.into(),
                thread_id: None,
                text: text.into(),
                destination: Box::new(Destination::WhatsApp {
                    account: self.account.clone(),
                    phone: self.phone.clone(),
                    contact: contact.into(),
                    message: message.into(),
                    attachment,
                }),
            });
        }
        Ok(events)
    }

    fn verified_payload(&self, header: &str, body: &[u8]) -> Result<Value, Error> {
        if body.len() > MAX_BODY {
            return Err(Error::Payload);
        }
        let signature = signature_bytes(header).ok_or(Error::Authentication)?;
        let mut mac = verifier(&self.app_secret);
        mac.update(body);
        mac.verify_slice(&signature)
            .map_err(|_| Error::Authentication)?;

        let payload: Value = serde_json::from_slice(body).map_err(|_| Error::Payload)?;
        if !payload.is_object() {
            return Err(Error::Payload);
        }
        Ok(payload)
    }

    fn scoped_items<'a>(&'a self, payload: &'a Value) -> impl Iterator<Item = &'a Value> {
        array(&payload["entry"])
            .filter(|entry| {
                payload["object"] == "whatsapp_business_account"
                    && entry["id"].as_str() == Some(&self.account)
            })
            .flat_map(|entry| array(&entry["changes"]))
            .filter_map(|change| {
                let value = &change["value"];
                (change["field"] == "messages"
                    && value["messaging_product"] == "whatsapp"
                    && value["metadata"]["phone_number_id"].as_str() == Some(&self.phone)
                    && value["group_id"].is_null())
                .then_some(value)
            })
            .flat_map(|value| array(&value["messages"]))
            .filter(|item| {
                item["group_id"].is_null()
                    && item["context"]["group_id"].is_null()
                    && (item["recipient_type"].is_null() || item["recipient_type"] == "individual")
            })
    }
}

impl crate::Typing for WhatsApp {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        match to.destination.as_ref() {
            Destination::WhatsApp { account, phone, .. }
                if account == &self.account && phone == &self.phone =>
            {
                // Do not send a read receipt as a side effect of generic typing.
                Ok(crate::TypingOutcome::Unsupported)
            }
            _ => Err(Error::WrongDestination),
        }
    }
}

impl WhatsApp {
    /// Explicitly mark this message as read AND signal typing. The two actions
    /// are inseparable on the WhatsApp Business Cloud API. Unlike the common
    /// `Typing::typing` method, this sends a read receipt to the sender.
    pub async fn typing_and_mark_read(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        let message = match to.destination.as_ref() {
            Destination::WhatsApp {
                account,
                phone,
                message,
                ..
            } if account == &self.account && phone == &self.phone => message,
            _ => return Err(Error::WrongDestination),
        };
        let result = http::body_json(
            self.client
                .post(format!("{}/{}/messages", self.origin, self.phone))
                .header(AUTHORIZATION, self.authorization.clone())
                .json(&json!({
                    "messaging_product": "whatsapp",
                    "status": "read",
                    "message_id": message,
                    "typing_indicator": {"type": "text"}
                })),
        )
        .await?;
        if result["success"] != true {
            return Err(Error::ProviderRejected);
        }
        Ok(crate::TypingOutcome::Sent)
    }
}

impl Reply for WhatsApp {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        let (contact, message, _) = self.route(to)?;
        check_text(text, 4096)?;
        let payload = json!({
            "messaging_product": "whatsapp",
            "recipient_type": "individual",
            "context": {"message_id": message},
            "type": "text",
            "text": {"body": text, "preview_url": false},
        });
        self.send_message(contact, payload).await
    }

    #[cfg(feature = "formatting")]
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::WhatsApp {
            return Err(Error::WrongDestination);
        }
        self.reply(to, text.body()).await
    }
}

impl WhatsApp {
    fn route<'a>(
        &self,
        to: &'a Message,
    ) -> Result<(&'a str, &'a str, Option<&'a WhatsAppAttachment>), Error> {
        match to.destination.as_ref() {
            Destination::WhatsApp {
                account,
                phone,
                contact,
                message,
                attachment,
            } if account == &self.account && phone == &self.phone => {
                Ok((contact, message, attachment.as_ref()))
            }
            _ => Err(Error::WrongDestination),
        }
    }

    async fn send_message(&self, contact: &str, mut payload: Value) -> Result<Receipt, Error> {
        // Meta expects user IDs in 'recipient', phone numbers in 'to'. Use
        // exactly one; an ordinary phone number takes precedence if both exist.
        let recipient_key = if business_user_id(contact) {
            "recipient"
        } else {
            "to"
        };
        payload[recipient_key] = json!(contact);
        let value = http::body_json(
            self.client
                .post(format!("{}/{}/messages", self.origin, self.phone))
                .header(AUTHORIZATION, self.authorization.clone())
                .json(&payload),
        )
        .await?;
        let id = value["messages"][0]["id"]
            .as_str()
            .filter(|s| message_id(s))
            .ok_or(Error::Payload)?;
        Ok(Receipt {
            message_id: id.into(),
        })
    }
}

fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn credential(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn numeric_id(value: &str) -> bool {
    (1..=32).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn business_user_id(value: &str) -> bool {
    let Some((country, suffix)) = value.split_once('.') else {
        return false;
    };
    country.len() == 2
        && country.bytes().all(|byte| byte.is_ascii_uppercase())
        && (1..=128).contains(&suffix.len())
        && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn sender(item: &Value) -> Option<&str> {
    item["from_user_id"]
        .as_str()
        .filter(|value| business_user_id(value))
        .or_else(|| item["from"].as_str().filter(|value| numeric_id(value)))
}

fn message_id(value: &str) -> bool {
    value.starts_with("wamid.")
        && (7..=512).contains(&value.len())
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn verifier(secret: &str) -> Signature {
    Signature::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length")
}

fn signature_bytes(header: &str) -> Option<[u8; 32]> {
    let hex = header.strip_prefix("sha256=")?.as_bytes();
    if hex.len() != 64 {
        return None;
    }
    let nibble = |byte| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    let mut bytes = [0; 32];
    for (out, pair) in bytes.iter_mut().zip(hex.as_chunks::<2>().0) {
        *out = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::server;

    fn bot(account: &str, phone: &str) -> WhatsApp {
        WhatsApp::new("access-fixture", "app-secret", "verify-me", account, phone).unwrap()
    }

    fn sign(body: &[u8]) -> String {
        let mut hmac = verifier("app-secret");
        hmac.update(body);
        format!("sha256={:x}", hmac.finalize().into_bytes())
    }

    fn event(id: &str, from: &str) -> Value {
        json!({"from":from,"id":id,"type":"text","text":{"body":"ping"}})
    }

    fn entry(account: &str, phone: &str, messages: Vec<Value>) -> Value {
        json!({"id":account,"changes":[{
            "field":"messages",
            "value":{"messaging_product":"whatsapp","metadata":{"phone_number_id":phone},"messages":messages}
        }]})
    }

    #[test]
    fn validates_challenge_and_authenticates_exact_raw_bytes() {
        let bot = bot("1234", "5678");
        assert_eq!(bot.challenge("subscribe", "verify-me", "001"), Ok("001"));
        assert_eq!(
            bot.challenge("subscribe", "verify-mE", "001"),
            Err(Error::Authentication)
        );
        assert_eq!(
            bot.challenge("publish", "verify-me", "001"),
            Err(Error::Authentication)
        );
        assert_eq!(
            bot.challenge("subscribe", "verify-me", ""),
            Err(Error::Payload)
        );
        // OpenSSL fixture for key "app-secret" and bytes "{}".
        let body = br#"{}"#;
        let signature = "sha256=bd9549eb87a414d3df28b5a60ea86d4a11e2f1c6258edbd18f56d3c23c0f908d";
        assert!(bot.events(signature, body).unwrap().is_empty());
        assert!(matches!(
            bot.events(signature, br#"{ }"#),
            Err(Error::Authentication)
        ));
        assert!(matches!(
            bot.events("sha256=z", body),
            Err(Error::Authentication)
        ));
        assert!(matches!(
            bot.events(signature, &vec![b' '; MAX_BODY + 1]),
            Err(Error::Payload)
        ));
    }

    #[tokio::test]
    async fn processes_bound_batches_and_replies_with_exact_contact_and_context() {
        let (url, requests) = server(vec![(
            200,
            "",
            json!({"messages":[{"id":"wamid.sent"}]}).to_string(),
        )]);
        let mut connector = bot("1234", "5678");
        connector.origin = url;
        let payload = json!({
            "object":"whatsapp_business_account",
            "entry":[
                entry("other", "5678", vec![event("wamid.other", "1212")]),
                entry("1234", "9999", vec![event("wamid.phone", "1212")]),
                entry("1234", "5678", vec![
                    event("wamid.first", "15125550100"),
                    event("wamid.first", "15125550100"),
                    event("wamid.second", "15125550101"),
                    event("wamid.path", "../123"),
                    json!({"id":"wamid.group","from":"15125550100","type":"text",
                        "text":{"body":"ping"},"group_id":"group-example"}),
                    json!({"id":"wamid.image","from":"15125550100","type":"image"}),
                    json!({"id":"wamid.status","status":"delivered"}),
                ])
            ]
        });
        let body = serde_json::to_vec(&payload).unwrap();
        let events = connector.events(&sign(&body), &body).unwrap();
        assert_eq!(
            events.iter().map(Message::event_id).collect::<Vec<_>>(),
            ["wamid.first", "wamid.second"]
        );
        assert_eq!(events[0].provider(), Provider::WhatsApp);
        assert_eq!(events[1].sender_id(), "15125550101");
        assert_eq!(events[1].conversation_id(), "15125550101");
        assert_eq!(events[1].thread_id(), None);
        assert_eq!(events[1].text(), "ping");
        assert_eq!(
            bot("9999", "5678").reply(&events[1], "pong").await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            bot("1234", "9999").reply(&events[1], "pong").await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            connector.reply(&events[1], &"q".repeat(4097)).await,
            Err(Error::TextLimit)
        );
        assert_eq!(
            connector
                .reply(&events[1], "pong")
                .await
                .unwrap()
                .message_id,
            "wamid.sent"
        );
        let request = requests.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(request.request, "POST /5678/messages HTTP/1.1\r\n");
        assert!(
            request
                .headers
                .iter()
                .any(|line| line.eq_ignore_ascii_case("Authorization: Bearer access-fixture"))
        );
        assert_eq!(
            request.body,
            json!({
                "messaging_product":"whatsapp","recipient_type":"individual","to":"15125550101",
                "context":{"message_id":"wamid.second"},"type":"text",
                "text":{"body":"pong","preview_url":false}
            })
        );
    }

    #[tokio::test]
    async fn username_only_bsuid_replies_use_recipient_without_phone_fallback() {
        let (url, calls) = server(vec![(
            200,
            "",
            json!({"messages":[{"id":"wamid.sent"}]}).to_string(),
        )]);
        let mut connector = bot("1234", "5678");
        connector.origin = url;
        let payload = json!({
            "object":"whatsapp_business_account",
            "entry":[entry("1234","5678",vec![
                json!({"from_user_id":"US.Ab123","id":"wamid.username","type":"text","text":{"body":"ping"}}),
                json!({"from_user_id":"US.Ab123","from":"15125550100","id":"wamid.both","type":"text","text":{"body":"ping"}}),
                json!({"from_user_id":"US.bad/path","id":"wamid.ignored","type":"text","text":{"body":"ping"}}),
            ])]
        });
        let body = serde_json::to_vec(&payload).unwrap();
        let events = connector.events(&sign(&body), &body).unwrap();
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|event| event.sender_id() == "US.Ab123"));
        connector.reply(&events[0], "pong").await.unwrap();
        let call = calls.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(call.body["recipient"], "US.Ab123");
        assert!(call.body.get("to").is_none());
        assert_eq!(call.body["context"]["message_id"], "wamid.username");
    }

    #[tokio::test]
    async fn graph_rejection_does_not_fall_back_to_an_unquoted_message() {
        let (url, requests) = server(vec![(
            400,
            "",
            r#"{"error":{"message":"rejected"}}"#.into(),
        )]);
        let mut connector = bot("1234", "5678");
        connector.origin = url;
        let body = serde_json::to_vec(&json!({
            "object":"whatsapp_business_account",
            "entry":[entry("1234","5678",vec![event("wamid.original", "15125550100")])]
        }))
        .unwrap();
        let events = connector.events(&sign(&body), &body).unwrap();
        assert_eq!(
            connector.reply(&events[0], "pong").await,
            Err(Error::Rejected(400))
        );
        let call = requests.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(call.body["context"]["message_id"], "wamid.original");
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn generic_typing_does_not_mark_read_but_named_opt_in_uses_exact_stanza() {
        use crate::{Typing, TypingOutcome};
        let (url, calls) = server(vec![(200, "", json!({"success":true}).to_string())]);
        let mut connector = bot("1234", "5678");
        connector.origin = url.clone();
        let mut other = bot("1234", "9999");
        other.origin = url;
        let payload = json!({"object":"whatsapp_business_account","entry":[
            entry("1234","5678",vec![event("wamid.first","15125550100")])
        ]});
        let body = serde_json::to_vec(&payload).unwrap();
        let events = connector.events(&sign(&body), &body).unwrap();
        assert_eq!(other.typing(&events[0]).await, Err(Error::WrongDestination));
        assert_eq!(
            other.typing_and_mark_read(&events[0]).await,
            Err(Error::WrongDestination)
        );
        assert_eq!(
            connector.typing(&events[0]).await,
            Ok(TypingOutcome::Unsupported)
        );
        assert!(calls.try_recv().is_err());
        assert_eq!(
            connector.typing_and_mark_read(&events[0]).await,
            Ok(TypingOutcome::Sent)
        );
        let call = calls.recv().unwrap();
        assert!(call.request.starts_with("POST /5678/messages "));
        assert!(
            call.headers
                .iter()
                .any(|h| h.eq_ignore_ascii_case("Authorization: Bearer access-fixture"))
        );
        assert_eq!(
            call.body,
            json!({"messaging_product":"whatsapp","status":"read",
            "message_id":"wamid.first","typing_indicator":{"type":"text"}})
        );
        assert!(calls.try_recv().is_err());
    }

    #[tokio::test]
    async fn native_buttons_wait_for_a_known_selection_from_the_exact_actor_and_prompt() {
        let (url, requests) = server(vec![(
            200,
            "",
            json!({"messages":[{"id":"wamid.menu"}]}).to_string(),
        )]);
        let mut connector = bot("1234", "5678");
        connector.origin = url;
        let make_body = |entries: Vec<Value>| {
            json!({"object":"whatsapp_business_account","entry":entries}).to_string()
        };
        let body = make_body(vec![entry(
            "1234",
            "5678",
            vec![event("wamid.first", "15125550100")],
        )]);
        let incoming = connector
            .events(&sign(body.as_bytes()), body.as_bytes())
            .unwrap();
        let buttons = [
            WhatsAppQuickReplyButton {
                id: "select_fast",
                title: "Fast",
            },
            WhatsAppQuickReplyButton {
                id: "select_thorough",
                title: "Thorough",
            },
        ];
        for invalid in [vec![], vec![buttons[0]; 2], vec![buttons[0]; 4]] {
            assert!(matches!(
                connector
                    .reply_with_quick_buttons(&incoming[0], "Choose", &invalid)
                    .await,
                Err(Error::Configuration)
            ));
        }
        assert!(requests.try_recv().is_err());
        let menu = connector
            .reply_with_quick_buttons(&incoming[0], "Choose", &buttons)
            .await
            .unwrap();
        assert_eq!(menu.message_id(), "wamid.menu");
        let req = requests.recv().unwrap();
        assert!(req.request.starts_with("POST /5678/messages "));
        assert_eq!(
            req.body,
            json!({
                "messaging_product":"whatsapp", "recipient_type":"individual",
                "to":"15125550100", "context":{"message_id":"wamid.first"}, "type":"interactive",
                "interactive":{"type":"button","body":{"text":"Choose"},"action":{"buttons":[
                    {"type":"reply","reply":{"id":"select_fast","title":"Fast"}},
                    {"type":"reply","reply":{"id":"select_thorough","title":"Thorough"}}
                ]}}
            })
        );
        let choice = |id, actor, prompt, button| {
            json!({"id":id,"type":"interactive","from":actor,"context":{"id":prompt},
                "interactive":{"type":"button_reply","button_reply":{"id":button,"title":"Ignored"}}})
        };
        let accepted = choice("wamid.clicked", "15125550100", "wamid.menu", "select_fast");
        let payload = make_body(vec![
            entry(
                "9999",
                "5678",
                vec![choice(
                    "wamid.wrong_account",
                    "15125550100",
                    "wamid.menu",
                    "select_fast",
                )],
            ),
            entry(
                "1234",
                "9999",
                vec![choice(
                    "wamid.wrong_phone",
                    "15125550100",
                    "wamid.menu",
                    "select_fast",
                )],
            ),
            entry(
                "1234",
                "5678",
                vec![
                    choice(
                        "wamid.wrong_actor",
                        "15125550101",
                        "wamid.menu",
                        "select_fast",
                    ),
                    choice(
                        "wamid.wrong_prompt",
                        "15125550100",
                        "wamid.other",
                        "select_fast",
                    ),
                    choice(
                        "wamid.unknown_button",
                        "15125550100",
                        "wamid.menu",
                        "run_something",
                    ),
                    accepted.clone(),
                    accepted,
                ],
            ),
        ]);
        let body = payload.as_bytes();
        assert!(matches!(
            connector.quick_reply_selections("sha256=xyz", body, &menu),
            Err(Error::Authentication)
        ));
        assert!(matches!(
            bot("1234", "9999").quick_reply_selections(&sign(body), body, &menu),
            Err(Error::WrongDestination)
        ));
        assert!(connector.events(&sign(body), body).unwrap().is_empty());
        assert_eq!(
            connector
                .quick_reply_selections(&sign(body), body, &menu)
                .unwrap(),
            [WhatsAppQuickReplySelection {
                event_id: "wamid.clicked".into(),
                button_id: "select_fast".into()
            }]
        );
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn native_list_bounds_and_signed_row_selection_are_distinct_from_buttons() {
        let (url, requests) = server(vec![(
            200,
            "",
            json!({"messages":[{"id":"wamid.list"}]}).to_string(),
        )]);
        let mut connector = bot("1234", "5678");
        connector.origin = url;
        let wrap = |messages| {
            json!({"object":"whatsapp_business_account","entry":[entry("1234","5678",messages)]})
                .to_string()
        };
        let body = wrap(vec![event("wamid.initial", "15125550100")]);
        let incoming = connector
            .events(&sign(body.as_bytes()), body.as_bytes())
            .unwrap();
        let ids = (0..11).map(|i| format!("row_{i}")).collect::<Vec<_>>();
        let rows = ids
            .iter()
            .map(|id| WhatsAppListRow {
                id,
                title: id,
                description: None,
            })
            .collect::<Vec<_>>();
        let long_title = "x".repeat(25);
        let long_description = "x".repeat(73);
        for invalid in [
            vec![],
            rows.clone(),
            vec![rows[0], rows[0]],
            vec![WhatsAppListRow {
                title: &long_title,
                ..rows[0]
            }],
            vec![WhatsAppListRow {
                description: Some(&long_description),
                ..rows[0]
            }],
        ] {
            assert!(matches!(
                connector
                    .reply_with_list(&incoming[0], "Choose", "Options", &invalid)
                    .await,
                Err(Error::Configuration)
            ));
        }
        assert!(matches!(
            connector
                .reply_with_list(&incoming[0], "Choose", &"x".repeat(21), &rows[0..1])
                .await,
            Err(Error::Configuration)
        ));
        assert!(requests.try_recv().is_err());

        let mut accepted_rows = rows[..10].to_vec();
        accepted_rows[0].description = Some("First option");
        let list = connector
            .reply_with_list(&incoming[0], "Choose", "Options", &accepted_rows)
            .await
            .unwrap();
        assert_eq!(list.message_id(), "wamid.list");
        let req = requests.recv().unwrap();
        assert!(req.request.starts_with("POST /5678/messages "));
        let wire_rows = accepted_rows
            .iter()
            .map(|row| {
                let mut item = json!({"id":row.id,"title":row.title});
                if let Some(description) = row.description {
                    item["description"] = json!(description);
                }
                item
            })
            .collect::<Vec<_>>();
        assert_eq!(
            req.body,
            json!({
                "messaging_product":"whatsapp","recipient_type":"individual",
                "to":"15125550100","context":{"message_id":"wamid.initial"},"type":"interactive",
                "interactive":{"type":"list","body":{"text":"Choose"},
                  "action":{"button":"Options","sections":[{"rows":wire_rows}]}}
            })
        );
        let click = |event_id, actor, quoted, kind: &str, row| {
            json!({"id":event_id,"from":actor,"type":"interactive","context":{"id":quoted},
                "interactive":{"type":kind,(kind):{"id":row}}})
        };
        let valid = click(
            "wamid.valid",
            "15125550100",
            "wamid.list",
            "list_reply",
            "row_9",
        );
        let body = wrap(vec![
            click(
                "wamid.button",
                "15125550100",
                "wamid.list",
                "button_reply",
                "row_9",
            ),
            click(
                "wamid.row",
                "15125550100",
                "wamid.list",
                "list_reply",
                "row_10",
            ),
            click(
                "wamid.actor",
                "15125550101",
                "wamid.list",
                "list_reply",
                "row_9",
            ),
            click(
                "wamid.prompt",
                "15125550100",
                "wamid.other",
                "list_reply",
                "row_9",
            ),
            valid.clone(),
            valid,
        ]);
        let body = body.as_bytes();
        assert!(matches!(
            connector.list_selections("sha256=xyz", body, &list),
            Err(Error::Authentication)
        ));
        assert!(matches!(
            bot("1234", "9999").list_selections(&sign(body), body, &list),
            Err(Error::WrongDestination)
        ));
        assert!(connector.events(&sign(body), body).unwrap().is_empty());
        assert_eq!(
            connector.list_selections(&sign(body), body, &list).unwrap(),
            [WhatsAppListSelection {
                event_id: "wamid.valid".into(),
                row_id: "row_9".into()
            }]
        );
        assert!(requests.try_recv().is_err());
    }
}
