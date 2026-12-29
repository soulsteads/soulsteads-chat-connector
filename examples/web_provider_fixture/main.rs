//! Manual Chromium/HTTP test harness for the framework-neutral WebChat provider.
#[allow(dead_code)]
#[path = "../agent_harness_fixture/main.rs"]
mod agent_fixture;
mod bench;
mod loopback;
#[path = "../support/web_ui.rs"]
mod web_ui;

use soulsteads_chat_connector::{
    AgentEvent, AttachmentChat, ToolDisplay, ToolUpdate, Turn, format::ToolStatus, web::WebChat,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (no_web_ui, args) = web_ui::arguments();
    match args.as_slice() {
        [] => {}
        [flag] if flag == "--version" || flag == "-V" => {
            println!("soulsteads-chat-web-fixture {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "Usage: soulsteads-chat-web-fixture [--no-web-ui|--help|--version]\nLocal synthetic WebChat developer bench. Set WEB_CHAT_PORT=0 for an ephemeral port. Binds only 127.0.0.1."
            );
            return Ok(());
        }
        _ => return Err("unexpected argument; see --help".into()),
    }
    if !web_ui::enabled(no_web_ui)? {
        eprintln!("Web UI disabled.");
        return Ok(());
    }
    let port = std::env::var("WEB_CHAT_PORT")
        .map(|value| value.parse::<u16>())
        .unwrap_or(Ok(8789))?;
    let listener =
        tokio::net::TcpListener::bind(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await?;
    let address = listener.local_addr()?;
    let show_fixture_tools = std::env::var_os("WEB_CHAT_FIXTURE_TOOLS").is_some();
    let (chat, mut inbox) = WebChat::new("local-demo")?;
    let bench = bench::Bench::default();
    let router = loopback::loopback_router(&chat, address, bench.clone())?;

    // This fixture does not run any tools, call an agent, or access the network.
    tokio::spawn(async move {
        while let Some(message) = inbox.recv().await {
            if bench.handle(&chat, &message).await {
                continue;
            }
            if message.attachment().is_some() {
                // The fixture returns the bytes; it neither opens nor executes them.
                let result = async {
                    let file = chat
                        .receive_attachment(&message)
                        .await?
                        .ok_or(soulsteads_chat_connector::Error::Payload)?;
                    chat.reply_with_attachment(
                        &message,
                        "The local demo received your file.",
                        &file,
                    )
                    .await
                }
                .await;
                if let Err(error) = result {
                    eprintln!("Could not return fixture file: {error}");
                }
                continue;
            }
            let mut turn = Turn::new(&chat, &message, ToolDisplay::default()).with_quoted_reply();
            let _ = turn.handle(AgentEvent::Typing).await;
            tokio::time::sleep(std::time::Duration::from_millis(650)).await;
            let result = async {
                if show_fixture_tools {
                    let mut tool =
                        ToolUpdate::new("fixture-check", "exec_command", ToolStatus::Running);
                    tool.command = Some("cargo test --locked");
                    tool.input = Some("fixture input should stay hidden");
                    turn.handle(AgentEvent::Tool(tool)).await?;
                    tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
                    let mut tool =
                        ToolUpdate::new("fixture-check", "exec_command", ToolStatus::Completed);
                    tool.output = Some("fixture output should stay hidden");
                    tool.exit_code = Some(0);
                    turn.handle(AgentEvent::Tool(tool)).await?;
                }
                turn.handle(AgentEvent::TextDelta("**Pong.**")).await?;
                let pause = if show_fixture_tools { 1200 } else { 350 };
                tokio::time::sleep(std::time::Duration::from_millis(pause)).await;
                turn.handle(AgentEvent::TextDelta(
                    " The local demo received your message.",
                ))
                .await?;
                turn.handle(AgentEvent::Final("")).await
            }
            .await;
            if let Err(error) = result {
                eprintln!("Could not add reply: {error}");
            }
        }
    });
    eprintln!("Open http://{address} (single local user, no login)");
    axum::serve(listener, router).await?;
    Ok(())
}
