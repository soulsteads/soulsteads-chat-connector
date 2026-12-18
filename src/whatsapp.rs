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
#[path = "../tests/unit/whatsapp.rs"]
mod tests;
