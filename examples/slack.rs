//! Minimal Events API webhook, restricted to one Slack user and channel.
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use soulsteads_chat_connector::{
    Message, Reply,
    slack::{Ingress, Slack},
};
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

#[derive(Clone)]
struct App {
    slack: Arc<Slack>,
    sender_id: String,
    channel_id: String,
    queue: mpsc::Sender<Message>,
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
        .route("/slack/events", post(event))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(state)
}

async fn event(State(state): State<App>, headers: HeaderMap, body: Bytes) -> Response {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let (Some(timestamp), Some(signature)) = (
        header("x-slack-request-timestamp"),
        header("x-slack-signature"),
    ) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    match state.slack.event(timestamp, signature, &body) {
        Ok(Ingress::Challenge(challenge)) => (StatusCode::OK, challenge).into_response(),
        Ok(Ingress::Message(message))
            if message.sender_id() == state.sender_id
                && message.conversation_id() == state.channel_id
                && message.text() == "ping" =>
        {
            let mut seen = state.seen.lock().unwrap();
            let id = message.event_id().to_owned();
            if seen.ids.contains(&id) {
                return StatusCode::OK.into_response();
            }
            if state.queue.try_send(message).is_err() {
                // Don't acknowledge or claim dedupe on a saturated queue.
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            seen.remember(id);
            StatusCode::OK.into_response()
        }
        Ok(_) => StatusCode::OK.into_response(),
        Err(
            soulsteads_chat_connector::Error::Authentication
            | soulsteads_chat_connector::Error::WrongDestination,
        ) => StatusCode::UNAUTHORIZED.into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let slack = Arc::new(Slack::new(
        std::env::var("SLACK_BOT_TOKEN")?,
        std::env::var("SLACK_SIGNING_SECRET")?,
        std::env::var("SLACK_WORKSPACE_ID")?,
        std::env::var("SLACK_APP_ID")?,
    )?);
    let (queue, mut rx) = mpsc::channel(32);
    let app = router(App {
        slack: slack.clone(),
        sender_id: std::env::var("SLACK_ALLOWED_USER")?,
        channel_id: std::env::var("SLACK_ALLOWED_CHANNEL")?,
        queue,
        seen: Arc::default(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8787").await?;
    tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            if let Err(error) = slack.reply(&message, "pong").await {
                eprintln!("Slack reply not confirmed: {error}");
            }
        }
    });
    eprintln!("Listening on 127.0.0.1:8787/slack/events");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmac::{Hmac, Mac};
    use serde_json::json;
    use sha2::Sha256;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[tokio::test]
    async fn real_webhook_acknowledges_only_admitted_work_and_rejects_forged_requests() {
        let (tx, mut rx) = mpsc::channel(1);
        let app = router(App {
            slack: Arc::new(Slack::new("xoxb-fixture", "test-signing-key", "T1", "A1").unwrap()),
            sender_id: "U1".into(),
            channel_id: "C1".into(),
            queue: tx,
            seen: Arc::default(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/slack/events", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::new();
        let post = |body: String, signed: bool| {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let mut mac = Hmac::<Sha256>::new_from_slice(b"test-signing-key").unwrap();
            mac.update(format!("v0:{ts}:{body}").as_bytes());
            let mut signature = "v0=".to_string();
            for b in mac.finalize().into_bytes() {
                use std::fmt::Write;
                write!(signature, "{b:02x}").unwrap();
            }
            if !signed {
                signature.push('0');
            }
            http.post(&url)
                .header("x-slack-request-timestamp", ts)
                .header("x-slack-signature", signature)
                .body(body)
                .send()
        };
        let message = |id, sender, channel| {
            json!({
                "team_id":"T1","api_app_id":"A1","type":"event_callback","event_id":id,
                "event":{"type":"message","text":"ping","user":sender,"channel":channel,"ts":"111.111"}
            }).to_string()
        };
        let challenge = post(
            json!({"type":"url_verification","challenge":"proof"}).to_string(),
            true,
        )
        .await
        .unwrap();
        assert_eq!(challenge.status(), 200);
        assert_eq!(challenge.text().await.unwrap(), "proof");
        assert_eq!(
            post(message("Ev1", "U1", "C1"), false)
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            post(message("Ev1", "outside", "C1"), true)
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            post(message("Ev1", "U1", "C2"), true)
                .await
                .unwrap()
                .status(),
            200
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(
            post(message("Ev1", "U1", "C1"), true)
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            post(message("Ev1", "U1", "C1"), true)
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            post(message("Ev2", "U1", "C1"), true)
                .await
                .unwrap()
                .status(),
            503
        );
        assert_eq!(rx.try_recv().unwrap().event_id(), "Ev1");
        assert_eq!(
            post(message("Ev2", "U1", "C1"), true)
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(rx.try_recv().unwrap().event_id(), "Ev2");
        task.abort();
    }
}
