//! Non-template, per-message WhatsApp Business choices.
use super::{WhatsApp, message_id, sender};
use crate::{
    Error, Message,
    access::{AccessPolicy, Interaction},
    check_text,
};
use serde_json::{Value, json};
use std::collections::HashSet;

/// A host-selected action ID and its user-facing button label.
#[derive(Clone, Copy, Debug)]
pub struct WhatsAppQuickReplyButton<'a> {
    pub id: &'a str,
    pub title: &'a str,
}

/// A sent button set, scoped to one delivery, configured phone, and actor.
pub struct WhatsAppQuickReplyMenu(SentMenu);

/// One row in a native static list picker.
#[derive(Clone, Copy, Debug)]
pub struct WhatsAppListRow<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub description: Option<&'a str>,
}

/// A sent static list, scoped to one delivery, configured phone, and actor.
pub struct WhatsAppListMenu(SentMenu);

struct SentMenu {
    account: String,
    phone: String,
    original: Message,
    message_id: String,
    choices: Vec<String>,
}

impl WhatsAppQuickReplyMenu {
    /// The provider-issued identifier of the message carrying the buttons.
    pub fn message_id(&self) -> &str {
        &self.0.message_id
    }
}

impl WhatsAppListMenu {
    /// The provider-issued identifier of the message carrying the list.
    pub fn message_id(&self) -> &str {
        &self.0.message_id
    }
}

/// One verified list-row click; not an authorization to run its action.
#[derive(Debug, Eq, PartialEq)]
pub struct WhatsAppListSelection {
    pub event_id: String,
    pub row_id: String,
}

/// A verified reply to a known button; not an authorization to run its action.
#[derive(Debug, Eq, PartialEq)]
pub struct WhatsAppQuickReplySelection {
    pub event_id: String,
    pub button_id: String,
}

impl WhatsApp {
    /// Quote the admitted message and send 1–3 buttons to its original sender.
    /// Requires a current Command grant for the original sender and chat.
    /// Call only within Meta's customer-service window. Provider rejection is
    /// returned as-is; never retries or falls back to a text reply.
    pub async fn reply_with_quick_buttons(
        &self,
        to: &Message,
        text: &str,
        buttons: &[WhatsAppQuickReplyButton<'_>],
        policy: &AccessPolicy<'_>,
    ) -> Result<WhatsAppQuickReplyMenu, Error> {
        if !policy.allows(to, Interaction::Command) {
            return Err(Error::Authentication);
        }
        check_text(text, 1024)?;
        if !(1..=3).contains(&buttons.len()) {
            return Err(Error::Configuration);
        }
        let mut ids = Vec::with_capacity(buttons.len());
        let mut titles = HashSet::new();
        let mut encoded = Vec::with_capacity(buttons.len());
        for button in buttons {
            if !valid_label(button.title, 20) || !titles.insert(button.title) {
                return Err(Error::Configuration);
            }
            add_choice_id(&mut ids, button.id)?;
            encoded.push(json!({
                "type": "reply",
                "reply": {"id": button.id, "title": button.title}
            }));
        }
        self.send_choices(to, text, "button", json!({"buttons": encoded}), ids)
            .await
            .map(WhatsAppQuickReplyMenu)
    }

    /// Quote the admitted message and send a single list of 1–10 rows to its
    /// original sender; requires a current Command grant. Call only within
    /// Meta's customer-service window.
    /// Provider rejection is returned as-is; no retry or text fallback.
    pub async fn reply_with_list(
        &self,
        to: &Message,
        text: &str,
        open_label: &str,
        rows: &[WhatsAppListRow<'_>],
        policy: &AccessPolicy<'_>,
    ) -> Result<WhatsAppListMenu, Error> {
        if !policy.allows(to, Interaction::Command) {
            return Err(Error::Authentication);
        }
        check_text(text, 1024)?;
        if !(1..=10).contains(&rows.len()) || !valid_label(open_label, 20) {
            return Err(Error::Configuration);
        }
        let mut ids = Vec::with_capacity(rows.len());
        let mut encoded = Vec::with_capacity(rows.len());
        for row in rows {
            if !valid_label(row.title, 24)
                || row
                    .description
                    .is_some_and(|description| !valid_label(description, 72))
            {
                return Err(Error::Configuration);
            }
            add_choice_id(&mut ids, row.id)?;
            let mut item = json!({"id": row.id, "title": row.title});
            if let Some(description) = row.description {
                item["description"] = json!(description);
            }
            encoded.push(item);
        }
        self.send_choices(
            to,
            text,
            "list",
            json!({"button": open_label, "sections": [{"rows": encoded}]}),
            ids,
        )
        .await
        .map(WhatsAppListMenu)
    }

    async fn send_choices(
        &self,
        original: &Message,
        text: &str,
        kind: &str,
        action: Value,
        choices: Vec<String>,
    ) -> Result<SentMenu, Error> {
        let (contact, message, _) = self.route(original)?;
        let receipt = self
            .send_message(
                contact,
                json!({
                    "messaging_product": "whatsapp",
                    "recipient_type": "individual",
                    "context": {"message_id": message},
                    "type": "interactive",
                    "interactive": {
                        "type": kind,
                        "body": {"text": text},
                        "action": action,
                    }
                }),
            )
            .await?;
        Ok(SentMenu {
            account: self.account.clone(),
            phone: self.phone.clone(),
            original: original.clone(),
            message_id: receipt.message_id,
            choices,
        })
    }

    /// Verify the exact raw Webhook body. Accept only a registered button ID
    /// from this menu's original actor and exact provider-issued message ID.
    /// This never dispatches actions. Hosts must retire expired/used menus,
    /// enforce additional action permissions, and deduplicate IDs across
    /// deliveries. Requires the current Command grant for the original chat.
    pub fn quick_reply_selections(
        &self,
        header: &str,
        body: &[u8],
        menu: &WhatsAppQuickReplyMenu,
        policy: &AccessPolicy<'_>,
    ) -> Result<Vec<WhatsAppQuickReplySelection>, Error> {
        Ok(self
            .menu_selections(header, body, &menu.0, "button_reply", policy)?
            .into_iter()
            .map(|(event_id, button_id)| WhatsAppQuickReplySelection {
                event_id,
                button_id,
            })
            .collect())
    }

    /// Verify signed list selections for this precise actor, message, and
    /// known row ID, with a current Command grant. Hosts still own additional
    /// action permissions, expiry, and replay checks.
    pub fn list_selections(
        &self,
        header: &str,
        body: &[u8],
        menu: &WhatsAppListMenu,
        policy: &AccessPolicy<'_>,
    ) -> Result<Vec<WhatsAppListSelection>, Error> {
        Ok(self
            .menu_selections(header, body, &menu.0, "list_reply", policy)?
            .into_iter()
            .map(|(event_id, row_id)| WhatsAppListSelection { event_id, row_id })
            .collect())
    }

    fn menu_selections(
        &self,
        header: &str,
        body: &[u8],
        menu: &SentMenu,
        reply_kind: &str,
        policy: &AccessPolicy<'_>,
    ) -> Result<Vec<(String, String)>, Error> {
        let payload = self.verified_payload(header, body)?;
        if menu.account != self.account || menu.phone != self.phone {
            return Err(Error::WrongDestination);
        }
        if !policy.allows(&menu.original, Interaction::Command) {
            return Ok(vec![]);
        }
        let mut seen = HashSet::new();
        Ok(self
            .scoped_items(&payload)
            .filter_map(|item| {
                if item["type"] != "interactive"
                    || item["interactive"]["type"] != reply_kind
                    || sender(item) != Some(menu.original.sender_id())
                    || item["context"]["id"].as_str() != Some(menu.message_id.as_str())
                {
                    return None;
                }
                let id = item["interactive"][reply_kind]["id"].as_str()?;
                let event_id = item["id"].as_str().filter(|id| message_id(id))?;
                if !menu.choices.iter().any(|choice| choice == id) || !seen.insert(event_id) {
                    return None;
                }
                Some((event_id.into(), id.into()))
            })
            .collect())
    }
}

fn add_choice_id(ids: &mut Vec<String>, value: &str) -> Result<(), Error> {
    if !(1..=64).contains(&value.len())
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || ids.iter().any(|id| id == value)
    {
        return Err(Error::Configuration);
    }
    ids.push(value.to_owned());
    Ok(())
}

fn valid_label(value: &str, limit: usize) -> bool {
    check_text(value, limit).is_ok()
        && value.trim() == value
        && !value.chars().any(char::is_control)
}
