//! Loopback-only test bench for the in-memory WebChat approval capability.
#[path = "support/web_ui.rs"]
mod web_ui;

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
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (no_web_ui, args) = web_ui::arguments();
    let threaded = match args.as_slice() {
        [] => false,
        [flag] if flag == "--thread" => true,
        [flag] if flag == "--version" || flag == "-V" => {
            println!(
                "soulsteads-chat-approval-fixture {}",
                env!("CARGO_PKG_VERSION")
            );
            return Ok(());
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "Usage: soulsteads-chat-approval-fixture [--thread] [--no-web-ui|--help|--version]\nLocal synthetic approval fixture. Uses an ephemeral 127.0.0.1 port and executes no action."
            );
            return Ok(());
        }
        _ => return Err("unexpected argument; see --help".into()),
    };
    if !web_ui::enabled(no_web_ui)? {
        eprintln!("Web UI disabled.");
        return Ok(());
    }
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
    axum::serve(listener, app).await?;
    Ok(())
}

const PAGE: &str = r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Approval fixture · Chat Connector · Soulsteads</title>
<style>
:root { color-scheme: light; font: 1rem/1.5 system-ui, sans-serif; background: #f3f5f7; color: #152333; }
main { max-width: 32rem; margin: 8vh auto; padding: 1.5rem; background: white; border: 1px solid #d8e0e8; border-top: 3px solid #146254; border-radius: .875rem; overflow-wrap: anywhere; }
h1 { font-size: 1.5rem; margin: 0; }
button { padding: .6rem 1rem; margin-top: .5rem; background: #146254; color: white; font: inherit; border: 1px solid currentColor; border-radius: .5rem; min-height: 44px; }
#deny { background: white; color: #982b3f; }
button:disabled { opacity: .65; }
:focus-visible { outline: 3px solid #1261c1; outline-offset: 3px; }
</style>
<main><svg aria-hidden="true" focusable="false" width="32" height="32" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M10 5H6Q3 5 3 8V15Q3 18 6 18V21L11 18H14M15 5V9M20 5V9M13 9H22V10A4.5 4.5 0 0 1 13 10ZM17.5 14.5V19"/></svg><p>Soulsteads · Chat Connector</p><h1>WebChat approval fixture</h1><p id="prompt"></p>
<button id="approve" disabled><svg aria-hidden="true" focusable="false" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12 10 18 20 6"/></svg> Approve</button> <button id="deny" disabled><svg aria-hidden="true" focusable="false" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6 18 18M6 18 18 6"/></svg> Deny</button>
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
