use soulsteads_chat_connector::{Reply, matrix::Matrix};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let room = std::env::var("MATRIX_ROOM_ID")?;
    let owner = std::env::var("MATRIX_ALLOWED_USER_ID")?;
    let matrix = Matrix::connect(
        &std::env::var("MATRIX_HOMESERVER")?,
        &std::env::var("MATRIX_ACCESS_TOKEN")?,
        [room],
    )
    .await?;
    let mut cursor = matrix.sync(None).await?.next_batch;
    loop {
        let batch = matrix.sync(Some(&cursor)).await?;
        if !batch.limited_rooms.is_empty() {
            return Err("Matrix reported a sync gap; no replies were sent for this batch".into());
        }
        for message in batch.messages {
            if message.sender_id() == owner && message.text().trim() == "ping" {
                matrix.reply(&message, "pong").await?;
            }
        }
        cursor = batch.next_batch;
    }
}
