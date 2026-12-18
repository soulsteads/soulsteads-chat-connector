use soulsteads_chat_connector::{Reply, telegram::Telegram};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bot = Telegram::new(std::env::var("TELEGRAM_BOT_TOKEN")?)?;
    let owner = std::env::var("TELEGRAM_OWNER_ID")?
        .parse::<u64>()?
        .to_string();
    let mut offset = None;
    loop {
        let batch = bot.poll(offset, 20).await?;
        for message in &batch.messages {
            if message.sender_id() == owner
                && message.conversation_id() == owner
                && message.text() == "ping"
            {
                bot.reply(message, "pong").await?;
            }
        }
        offset = batch.next_offset.or(offset);
    }
}
