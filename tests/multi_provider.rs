//! Two providers, one handler. Uses only the public API and sends no messages.

use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::Sha256;
use soulsteads_chat_connector::{
    Chat, Error, Message, Provider, Receipt, Reply, TypingOutcome,
    slack::{Ingress, Slack},
    whatsapp::WhatsApp,
};
use std::{
    collections::HashSet,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy)]
enum Origin<'a> {
    Slack(&'a Slack),
    WhatsApp(&'a WhatsApp),
}

impl Origin<'_> {
    fn provider(self) -> Provider {
        match self {
            Self::Slack(_) => Provider::Slack,
            Self::WhatsApp(_) => Provider::WhatsApp,
        }
    }

    async fn reply(self, event: &Message, text: &str) -> Result<Receipt, Error> {
        match self {
            Self::Slack(connector) => connector.reply(event, text).await,
            Self::WhatsApp(connector) => connector.reply(event, text).await,
        }
    }
}

struct Binding<'a> {
    // Unique per configured installation; assigned by the app, never parsed
    // from incoming message text. Select the binding before verification.
    installation: &'static str,
    origin: Origin<'a>,
    sender: &'static str,
    conversation: &'static str,
}

#[derive(Default)]
struct Handler {
    // This is an in-memory fixture, not a persistent delivery queue.
    seen: HashSet<(&'static str, String)>,
}

impl Handler {
    fn accept(&mut self, binding: &Binding<'_>, event: &Message) -> Option<&'static str> {
        if event.provider() != binding.origin.provider()
            || event.sender_id() != binding.sender
            || event.conversation_id() != binding.conversation
            || event.text() != "ping"
            || !self
                .seen
                .insert((binding.installation, event.event_id().to_owned()))
        {
            return None;
        }
        Some("pong")
    }
}

fn signed(secret: &[u8], data: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
    mac.update(data);
    format!("{:x}", mac.finalize().into_bytes())
}

fn slack_message(slack: &Slack, team: &str, user: &str) -> Message {
    let body = json!({
        "type":"event_callback","team_id":team,"api_app_id":"A1","event_id":"Ev1",
        "event":{"type":"message","text":"ping","user":user,"channel":"C1",
                 "ts":"111.222","thread_ts":"111.111"}
    })
    .to_string();
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .to_string();
    let signature = signed(b"slack-fixture", format!("v0:{time}:{body}").as_bytes());
    match slack
        .event(&time, &format!("v0={signature}"), body.as_bytes())
        .unwrap()
    {
        Ingress::Message(event) => event,
        _ => panic!("expected Slack text message"),
    }
}

fn whatsapp_message(whatsapp: &WhatsApp) -> Message {
    let body = json!({
        "object":"whatsapp_business_account",
        "entry":[{"id":"1234","changes":[{"field":"messages","value":{
            "messaging_product":"whatsapp","metadata":{"phone_number_id":"5678"},
            "messages":[{"from":"15125550100","id":"wamid.one","type":"text","text":{"body":"ping"}}]
        }}]}]
    })
    .to_string();
    let signature = signed(b"whatsapp-fixture", body.as_bytes());
    let mut messages = whatsapp
        .events(&format!("sha256={signature}"), body.as_bytes())
        .unwrap();
    assert_eq!(messages.len(), 1);
    messages.remove(0)
}

#[tokio::test]
async fn one_handler_keeps_installations_and_reply_origins_separate() {
    let slack_a = Slack::new("xoxb-one", "slack-fixture", "T1", "A1").unwrap();
    let slack_b = Slack::new("xoxb-two", "slack-fixture", "T2", "A1").unwrap();
    let whatsapp = WhatsApp::new("token", "whatsapp-fixture", "verify", "1234", "5678").unwrap();
    let a = Binding {
        installation: "slack-one",
        origin: Origin::Slack(&slack_a),
        sender: "U1",
        conversation: "C1",
    };
    let b = Binding {
        installation: "slack-two",
        origin: Origin::Slack(&slack_b),
        ..a
    };
    let w = Binding {
        installation: "wa-support",
        origin: Origin::WhatsApp(&whatsapp),
        sender: "15125550100",
        conversation: "15125550100",
    };

    let s1 = slack_message(&slack_a, "T1", "U1");
    let s2 = slack_message(&slack_b, "T2", "U1");
    let w1 = whatsapp_message(&whatsapp);
    let mut handler = Handler::default();
    assert_eq!(s1.event_id(), s2.event_id());
    assert_eq!(s1.thread_id(), Some("111.111"));
    assert_eq!(
        handler.accept(&a, &slack_message(&slack_a, "T1", "U99")),
        None
    );
    assert_eq!(handler.accept(&w, &s1), None);

    // Both connector types fit the same downstream agent-facing handler.
    // A provider-specific size failure and unavailable typing never send.
    async fn no_send(chat: &dyn Chat, event: &Message) {
        assert_eq!(
            chat.indicate_typing(event).await,
            Ok(TypingOutcome::Unsupported)
        );
        assert_eq!(
            chat.respond(event, &"*x* ".repeat(4_100)).await,
            Err(Error::TextLimit)
        );
    }
    no_send(&slack_a, &s1).await;
    no_send(&whatsapp, &w1).await;
    for (binding, event) in [(&a, &s1), (&w, &w1), (&b, &s2)] {
        assert_eq!(handler.accept(binding, event), Some("pong"));
        assert_eq!(handler.accept(binding, event), None);
        // The origin accepts this destination, then rejects the blank text
        // before any provider request. Wire-level sends are tested separately.
        assert_eq!(
            binding.origin.reply(event, " ").await,
            Err(Error::TextLimit)
        );
    }
    assert_eq!(
        b.origin.reply(&s1, "pong").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        a.origin.reply(&w1, "pong").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        w.origin.reply(&s1, "pong").await,
        Err(Error::WrongDestination)
    );
}
