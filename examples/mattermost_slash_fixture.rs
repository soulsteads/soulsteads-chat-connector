//! Disposable stdin/stdout fixture for testing an official Mattermost client.
//! This is not an HTTP server, and it never calls a model or executes a command.
use soulsteads_chat_connector::{
    Provider,
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    commands::{CommandCatalog, CommandSpec},
    mattermost::MattermostSlashCommand,
};
use std::{
    env,
    io::{self, Read},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let command = env::var("MM_FIXTURE_COMMAND")?;
    let team = env::var("MM_FIXTURE_TEAM")?;
    let token = env::var("MM_FIXTURE_TOKEN")?;
    let actor = env::var("MM_FIXTURE_ACTOR")?;
    let channel = env::var("MM_FIXTURE_CHANNEL")?;
    let thread = env::var("MM_FIXTURE_THREAD").unwrap_or_default();
    let authorization = env::var("MM_FIXTURE_AUTHORIZATION")?;
    let entries = [CommandSpec {
        name: &command,
        description: "Run the native menu fixture",
    }];
    let catalog = CommandCatalog::new(&entries)?;
    let hook = MattermostSlashCommand::new(&catalog, &command, &team, &token)?;
    let rules = [AccessRule {
        provider: Provider::Mattermost,
        conversation: &channel,
        context: if thread.is_empty() {
            ContextScope::Main
        } else {
            ContextScope::Thread(&thread)
        },
        sender: SenderScope::Exact(&actor),
        interaction: Interaction::Command,
    }];
    let mut body = Vec::new();
    io::stdin().take(16 * 1024 + 1).read_to_end(&mut body)?;
    let call = hook.admit(
        &authorization,
        "application/x-www-form-urlencoded",
        &body,
        &AccessPolicy::new(&rules),
    )?;
    println!(
        "{}",
        serde_json::json!({"response_type":"in_channel","text":format!("Fixture response: {}",call.arguments)})
    );
    Ok(())
}
