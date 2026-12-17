//! Loopback-only Cloud API webhook, restricted to one WhatsApp contact.
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use soulsteads_chat_connector::{Error, Message, Reply, whatsapp::WhatsApp};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

#[derive(Clone)]
struct App {
    whatsapp: Arc<WhatsApp>,
    allowed_sender: String,
    queue: mpsc::Sender<Vec<Message>>,
    seen: Arc<Mutex<Seen>>,
}

#[derive(Default)]
struct Seen {
    ids: HashSet<String>,
    order: VecDeque<String>,
}

impl Seen {
    fn remember(&mut self, id: String) {
        self.ids.insert(id.clone());
        self.order.push_back(id);
        if self.order.len() > 1024
            && let Some(oldest) = self.order.pop_front()
        {
            self.ids.remove(&oldest);
        }
    }
}

fn router(state: App) -> Router {
    Router::new()
        .route("/whatsapp/webhook", get(verify).post(delivery))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(state)
}

async fn verify(
    State(state): State<App>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let value = |key| query.get(key).map_or("", String::as_str);
    match state.whatsapp.challenge(
        value("hub.mode"),
        value("hub.verify_token"),
        value("hub.challenge"),
    ) {
        Ok(challenge) => challenge.to_owned().into_response(),
        Err(Error::Authentication) => StatusCode::FORBIDDEN.into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn delivery(State(state): State<App>, headers: HeaderMap, body: Bytes) -> StatusCode {
    let mut signatures = headers.get_all("x-hub-signature-256").iter();
    let Some(signature) = signatures.next().and_then(|value| value.to_str().ok()) else {
        return StatusCode::UNAUTHORIZED;
    };
    if signatures.next().is_some() {
        return StatusCode::UNAUTHORIZED;
    }
    let messages = match state.whatsapp.events(signature, &body) {
        Ok(events) => events,
        Err(Error::Authentication) => return StatusCode::UNAUTHORIZED,
        Err(_) => return StatusCode::BAD_REQUEST,
    };
    let mut seen = state.seen.lock().unwrap();
    let admitted: Vec<_> = messages
        .into_iter()
        .filter(|message| {
            message.sender_id() == state.allowed_sender
                && message.text() == "ping"
                && !seen.ids.contains(message.event_id())
        })
        .collect();
    if admitted.is_empty() {
        return StatusCode::OK;
    }
    // Preserve whole-batch admission; on saturation Meta can retry without
    // losing unqueued messages or redispatching partially queued work.
    let ids: Vec<_> = admitted
        .iter()
        .map(|message| message.event_id().to_owned())
        .collect();
    if state.queue.try_send(admitted).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    for id in ids {
        seen.remember(id);
    }
    StatusCode::OK
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let whatsapp = Arc::new(WhatsApp::new(
        std::env::var("WHATSAPP_ACCESS_TOKEN")?,
        std::env::var("WHATSAPP_APP_SECRET")?,
        std::env::var("WHATSAPP_VERIFY_TOKEN")?,
        std::env::var("WHATSAPP_BUSINESS_ACCOUNT_ID")?,
        std::env::var("WHATSAPP_PHONE_NUMBER_ID")?,
    )?);
    let (queue, mut rx) = mpsc::channel::<Vec<Message>>(32);
    let app = router(App {
        whatsapp: whatsapp.clone(),
        allowed_sender: std::env::var("WHATSAPP_ALLOWED_SENDER")?,
        queue,
        seen: Arc::default(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8788").await?;
    tokio::spawn(async move {
        while let Some(batch) = rx.recv().await {
            for message in batch {
                if let Err(error) = whatsapp.reply(&message, "pong").await {
                    eprintln!("WhatsApp reply not confirmed: {error}");
                }
            }
        }
    });
    eprintln!("Listening on 127.0.0.1:8788/whatsapp/webhook");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmac::{Hmac, Mac};
    use serde_json::json;
    use sha2::Sha256;

    #[tokio::test]
    async fn loopback_webhook_verifies_and_only_queues_admitted_messages() {
        let (queue, mut rx) = mpsc::channel(1);
        let app = router(App {
            whatsapp: Arc::new(
                WhatsApp::new("access-fixture", "app-secret", "verify-me", "1234", "5678").unwrap(),
            ),
            allowed_sender: "15125550100".into(),
            queue,
            seen: Arc::default(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/whatsapp/webhook", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let challenge = |token| {
            http.get(&url)
                .query(&[
                    ("hub.mode", "subscribe"),
                    ("hub.verify_token", token),
                    ("hub.challenge", "001"),
                ])
                .send()
        };
        assert_eq!(challenge("wrong").await.unwrap().status(), 403);
        let response = challenge("verify-me").await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.text().await.unwrap(), "001");
        let post = |id: &str, sender: &str, correct: bool| {
            let body = json!({
                "object":"whatsapp_business_account",
                "entry":[{"id":"1234","changes":[{"field":"messages","value":{
                    "messaging_product":"whatsapp","metadata":{"phone_number_id":"5678"},
                    "messages":[{"from":sender,"id":id,"type":"text","text":{"body":"ping"}}]
                }}]}]
            })
            .to_string();
            let mut mac = Hmac::<Sha256>::new_from_slice(if correct {
                b"app-secret"
            } else {
                b"bad-secret"
            })
            .unwrap();
            mac.update(body.as_bytes());
            http.post(&url)
                .header(
                    "x-hub-signature-256",
                    format!("sha256={:x}", mac.finalize().into_bytes()),
                )
                .body(body)
                .send()
        };
        let allowed = "15125550100";
        assert_eq!(
            post("wamid.invalid", allowed, false)
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            post("wamid.other", "15125550101", true)
                .await
                .unwrap()
                .status(),
            200
        );
        assert!(rx.try_recv().is_err());

        assert_eq!(
            post("wamid.one", allowed, true).await.unwrap().status(),
            200
        );
        assert_eq!(
            post("wamid.one", allowed, true).await.unwrap().status(),
            200
        );
        assert_eq!(
            post("wamid.two", allowed, true).await.unwrap().status(),
            503
        );
        assert_eq!(rx.try_recv().unwrap()[0].event_id(), "wamid.one");
        assert_eq!(
            post("wamid.two", allowed, true).await.unwrap().status(),
            200
        );
        assert_eq!(rx.try_recv().unwrap()[0].event_id(), "wamid.two");
        assert!(rx.try_recv().is_err());
        task.abort();
    }
}
