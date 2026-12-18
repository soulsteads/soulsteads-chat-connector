use super::*;
use crate::discord::{Scope, message as decode};
use axum::{Router, body::Bytes, http::HeaderMap, routing::post};

fn event() -> Value {
    json!({"id":"400","channel_id":"300","type":0,"content":"","author":{"id":"200"},
        "attachments":[{"id":"800","filename":"image.png","size":4,
            "url":"https://cdn.discordapp.com/attachments/300/800/image.png?ex=fake&hm=fake"}]})
}

#[tokio::test]
async fn gateway_attachment_only_and_cdn_fetch_are_scoped() {
    let msg = decode(&event(), "100", Scope::DirectMessages).unwrap();
    assert_eq!(msg.attachment().unwrap().filename, "image.png");
    assert_eq!(msg.text(), "");
    let wrong = Discord::new("fixture.token", "101").unwrap();
    assert!(matches!(
        wrong.receive_attachment(&msg).await,
        Err(Error::WrongDestination)
    ));
    let mut invalid = event();
    invalid["attachments"][0]["url"] = json!("https://example.com/attachments/300/800/image.png");
    assert!(decode(&invalid, "100", Scope::DirectMessages).is_none());
    let (url, requests) = crate::test_support::server(vec![(200, "", "data".into())]);
    let mut handle = DiscordAttachment::parse(&event()["attachments"][0]).unwrap();
    // Override only inside the fixture; parse never accepts loopback.
    handle.url = Url::parse(&format!("{url}/fixture-image.png")).unwrap();
    let mut incoming = msg;
    if let Destination::Discord { attachment, .. } = incoming.destination.as_mut() {
        *attachment = Some(handle);
    }
    let bot = Discord::new("fixture.token", "100").unwrap();
    let file = bot.receive_attachment(&incoming).await.unwrap().unwrap();
    assert_eq!(file.filename(), "image.png");
    assert_eq!(file.bytes(), b"data");
    let call = requests.recv().unwrap();
    assert!(call.request.starts_with("GET /fixture-image.png "));
    assert!(
        !call
            .headers
            .iter()
            .any(|value| value.to_ascii_lowercase().starts_with("authorization:"))
    );
}

#[tokio::test]
async fn attachment_reply_uses_native_upload_and_original_thread() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/channels/300/messages",
        post(|headers: HeaderMap, body: Bytes| async move {
            assert_eq!(headers[header::AUTHORIZATION], "Bot fixture.token");
            assert!(
                headers[header::CONTENT_TYPE]
                    .to_str()
                    .unwrap()
                    .starts_with("multipart/form-data; boundary=")
            );
            let body = std::str::from_utf8(&body).unwrap();
            assert!(body.contains("name=\"files[0]\"; filename=\"report.txt\""));
            assert!(body.contains("\r\n\r\nartifact bytes\r\n"));
            let payload_json = body
                .split("name=\"payload_json\"")
                .nth(1)
                .unwrap()
                .split("\r\n\r\n")
                .nth(1)
                .unwrap()
                .lines()
                .next()
                .unwrap();
            let payload: Value = serde_json::from_str(payload_json).unwrap();
            assert_eq!(
                payload["attachments"],
                json!([{"id":0,"filename":"report.txt"}])
            );
            assert_eq!(
                payload["message_reference"],
                json!({"message_id":"400","channel_id":"300","fail_if_not_exists":true})
            );
            assert_eq!(
                payload["allowed_mentions"],
                json!({"parse":[],"replied_user":false})
            );
            assert!(payload.get("content").is_none());
            axum::Json(json!({"id":"500","channel_id":"300"}))
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut bot = Discord::new("fixture.token", "100").unwrap();
    bot.api = api;
    let msg = decode(&event(), "100", Scope::DirectMessages).unwrap();
    let file = Attachment::new("report.txt", b"artifact bytes".to_vec()).unwrap();
    assert_eq!(
        bot.reply_with_attachment(&msg, "", &file)
            .await
            .unwrap()
            .message_id,
        "500"
    );
    server.abort();
}
