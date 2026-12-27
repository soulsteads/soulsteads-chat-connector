use soulsteads_chat_connector::{Reply, mattermost::Mattermost};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let allowed_user = std::env::var("MATTERMOST_ALLOWED_USER_ID")?;
    let allowed_channel = std::env::var("MATTERMOST_ALLOWED_CHANNEL_ID")?;
    let mattermost = Mattermost::new(
        &std::env::var("MATTERMOST_SITE_URL")?,
        &std::env::var("MATTERMOST_BOT_TOKEN")?,
        std::env::var("MATTERMOST_BOT_USER_ID")?,
    )?;
    let mut gateway = mattermost.connect().await?;
    eprintln!("Listening for ping from the allowed user and channel.");
    loop {
        let message = gateway.next_message().await?;
        if message.sender_id() == allowed_user
            && message.conversation_id() == allowed_channel
            && message.text().trim() == "ping"
        {
            mattermost.reply(&message, "pong").await?;
        }
    }
}
