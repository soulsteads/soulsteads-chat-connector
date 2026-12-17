//! Loopback-only test bench for the in-memory WebChat approval capability.
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::Html,
    routing::{get, post},
};
use serde_json::{Value, json};
use soulsteads_chat_connector::{
    Provider,
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    web::{WebApprovalChoice, WebChat, WebPendingApproval},
};
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::Mutex};

#[derive(Clone)]
struct Fixture {
    chat: WebChat,
    pending: Arc<Mutex<WebPendingApproval>>,
    threaded: bool,
}

fn rule(threaded: bool) -> AccessRule<'static> {
    AccessRule {
        provider: Provider::Web,
        conversation: "fixture-room",
        context: if threaded {
            ContextScope::Thread("job")
        } else {
            ContextScope::Main
        },
        sender: SenderScope::Exact("fixture-user"),
        interaction: Interaction::Approval,
    }
}

async fn prompt(State(app): State<Fixture>) -> Json<Value> {
    let pending = app.pending.lock().await;
    let rows = app.chat.snapshot_after(0).unwrap().messages;
    let row = rows
        .iter()
        .find(|row| row.id == pending.prompt_id())
        .unwrap();
    Json(json!({"id":row.id,"text":row.text}))
}

async fn click(State(app): State<Fixture>, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let (Some(id), Some(choice)) = (
        body["id"].as_u64(),
        match body["choice"].as_str() {
            Some("approve") => Some(WebApprovalChoice::Approve),
            Some("deny") => Some(WebApprovalChoice::Deny),
            _ => None,
        },
    ) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"result":"Invalid selection"})),
        );
    };
    let mut pending = app.pending.lock().await;
    // Test fixture only: fixed disposable identity. A real host obtains this
    // actor from its authenticated browser session, never from request fields.
    match app.chat.admit_approval_click(
        &mut pending,
        "fixture-user",
        id,
        choice,
        &AccessPolicy::new(&[rule(app.threaded)]),
    ) {
        Ok(choice) => (
            StatusCode::OK,
            Json(json!({"result":match choice {
                WebApprovalChoice::Approve => "Approval captured; nothing executed.",
                WebApprovalChoice::Deny => "Denial captured; nothing executed.",
            }})),
        ),
        Err(_) => (
            StatusCode::CONFLICT,
            Json(json!({"result":"Approval unavailable."})),
        ),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let threaded = std::env::args().any(|arg| arg == "--thread");
    let (chat, mut incoming) = if threaded {
        WebChat::for_thread("fixture-room", "job").unwrap()
    } else {
        WebChat::new("fixture-room").unwrap()
    };
    chat.submit("fixture-user", "Request a fixture approval")
        .unwrap();
    let message = incoming.recv().await.unwrap();
    let pending = chat
        .post_approval_prompt(
            &message,
            "Approve this fixture action?",
            Duration::from_secs(60),
            &AccessPolicy::new(&[rule(threaded)]),
        )
        .unwrap();
    let state = Fixture {
        chat,
        pending: Arc::new(Mutex::new(pending)),
        threaded,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    eprintln!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route("/prompt", get(prompt))
        .route("/decision", post(click))
        .with_state(state);
    axum::serve(listener, app).await.unwrap();
}

const PAGE: &str = r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Disposable approval test</title>
<main><h1>WebChat approval fixture</h1><p id="prompt"></p>
<button id="approve" disabled>✅ Approve</button> <button id="deny" disabled>❌ Deny</button>
<p id="status" role="status"></p></main>
<script>
(async () => {
  const result = await fetch('/prompt').then(r => r.json());
  document.querySelector('#prompt').textContent = result.text;
  for (const choice of ['approve','deny']) {
    const button = document.querySelector('#'+choice);
    button.disabled = false;
    button.addEventListener('click', async () => {
      const response = await fetch('/decision',{method:'POST',headers:{'Content-Type':'application/json'},
        body:JSON.stringify({id:result.id,choice})});
      document.querySelector('#status').textContent = (await response.json()).result;
    });
  }
})();
</script></html>"#;
