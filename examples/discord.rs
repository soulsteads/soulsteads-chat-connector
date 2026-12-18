use soulsteads_chat_connector::{
    Reply,
    discord::{Discord, ListenerEvent, Scope},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let allowed_user = std::env::var("DISCORD_ALLOWED_USER_ID")?;
    let discord = Discord::new(
        std::env::var("DISCORD_BOT_TOKEN")?,
        std::env::var("DISCORD_BOT_USER_ID")?,
    )?;
    let mut listener = discord.listen(Scope::DirectMessages).await?;
    eprintln!("Listening for direct messages from the allowed user.");
    loop {
        match listener.next_event().await? {
            ListenerEvent::Message(message) => {
                if message.sender_id() == allowed_user && message.text().trim() == "ping" {
                    discord.reply(&message, "pong").await?;
                }
            }
            ListenerEvent::Gap { reason, error } => {
                return Err(format!(
                    "Discord may have missed messages ({reason:?}): {error}. Restart explicitly to start a new session."
                )
                .into());
            }
        }
    }
}
