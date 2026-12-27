use super::*;
use axum::{
    Json, Router, body::to_bytes, extract::Request, http::StatusCode, response::IntoResponse,
};

// A small PNG used unchanged in download and multipart upload.
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0,
    0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 252, 255, 31, 0, 3, 3, 2, 0,
    239, 162, 167, 91, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];
const FILE: &[u8] = b"field notes";
fn event(media: Value) -> Value {
    let mut m = json!({"chat":{"id":-1005},"from":{"id":92,"is_bot":false},"message_id":11,
        "is_topic_message":true,"message_thread_id":8});
    m.as_object_mut()
        .unwrap()
        .extend(media.as_object().unwrap().clone());
    m
}

#[tokio::test]
async fn documents_and_photos_round_trip_into_original_forum_topic() {
    let photo = event(json!({"caption":"image caption","photo":[
        {"file_id":"thumb","file_size":8,"width":20,"height":20},
        {"file_id":"full","file_size":PNG.len(),"width":120,"height":120},
        {"file_id":"too-large","file_size":MAX_ATTACHMENT_BYTES+1,"width":240,"height":240}
    ]}));
    let document =
        event(json!({"document":{"file_id":"doc","file_name":"notes.txt","file_size":FILE.len()}}));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new().fallback(move |request: Request| {
        let tx = tx.clone();
        let photo = photo.clone();
        let document = document.clone();
        async move {
            let path = request.uri().path().to_owned();
            let method = request.method().clone();
            let body = to_bytes(request.into_body(), MAX_ATTACHMENT_BYTES + 4096)
                .await
                .unwrap();
            tx.send((method, path.clone(), body.clone())).unwrap();
            match path.as_str() {
                "/bot10:fixture/getUpdates" => Json(json!({"ok":true,"result":[
                    {"update_id":1,"message":photo},{"update_id":2,"message":document}
                ]}))
                .into_response(),
                "/bot10:fixture/getFile" => {
                    let body: Value = serde_json::from_slice(&body).unwrap();
                    let (path, size) = match body["file_id"].as_str().unwrap() {
                        "full" => ("photos/file_1.png", PNG.len()),
                        "doc" => ("documents/file_2.txt", FILE.len()),
                        other => panic!("unexpected media fixture {other}"),
                    };
                    Json(json!({"ok":true,"result":{"file_path":path,"file_size":size}}))
                        .into_response()
                }
                "/file/bot10:fixture/photos/file_1.png" => PNG.into_response(),
                "/file/bot10:fixture/documents/file_2.txt" => FILE.into_response(),
                "/bot10:fixture/sendDocument" => Json(json!({
                    "ok":true,"result":{"chat":{"id":-1005},"message_id":13}
                }))
                .into_response(),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut telegram = Telegram::new("10:fixture").unwrap();
    telegram.origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let incoming = telegram.poll(None, 0).await.unwrap();
    assert_eq!(incoming.next_offset, Some(3));
    assert_eq!(incoming.messages.len(), 2);
    assert_eq!(incoming.messages[0].text(), "image caption");
    assert_eq!(incoming.messages[1].text(), "");
    let other = Telegram::new("11:fixture").unwrap();
    assert!(matches!(
        other.receive_attachment(&incoming.messages[0]).await,
        Err(Error::WrongDestination)
    ));
    for (index, (message, expected)) in incoming.messages.iter().zip([PNG, FILE]).enumerate() {
        assert_eq!(message.thread_id(), Some("8"));
        let received = telegram.receive_attachment(message).await.unwrap().unwrap();
        assert_eq!(received.filename(), ["photo.png", "notes.txt"][index]);
        assert_eq!(received.bytes(), expected);
        assert_eq!(
            telegram
                .reply_with_attachment(message, ["**Ready**", ""][index], &received)
                .await
                .unwrap()
                .message_id,
            "13"
        );
    }
    let mut paths = Vec::new();
    while let Ok((method, path, body)) = rx.try_recv() {
        paths.push(path.clone());
        if path.ends_with("sendDocument") {
            assert_eq!(method, "POST");
            let wire = String::from_utf8_lossy(&body);
            assert!(wire.contains("name=\"chat_id\"\r\n\r\n-1005\r\n"));
            assert!(wire.contains("name=\"message_thread_id\"\r\n\r\n8\r\n"));
            assert!(wire.contains(r#""allow_sending_without_reply":false"#));
            assert!(wire.contains(r#""message_id":11"#));
            if body.windows(PNG.len()).any(|window| window == PNG) {
                assert!(wire.contains("filename=\"photo.png\""));
                assert!(
                    wire.contains("Content-Type: image/png")
                        || wire.contains("content-type: image/png")
                );
                assert!(wire.contains("<b>Ready</b>"));
            } else {
                assert!(wire.contains("filename=\"notes.txt\""));
                assert!(wire.contains("field notes"));
                assert!(!wire.contains("name=\"caption\""));
            }
        }
    }
    assert_eq!(
        paths,
        [
            "/bot10:fixture/getUpdates",
            "/bot10:fixture/getFile",
            "/file/bot10:fixture/photos/file_1.png",
            "/bot10:fixture/sendDocument",
            "/bot10:fixture/getFile",
            "/file/bot10:fixture/documents/file_2.txt",
            "/bot10:fixture/sendDocument",
        ]
    );
    server.abort();
}

#[tokio::test]
async fn oversized_inbound_document_is_reported_without_a_download() {
    let telegram = Telegram::new("10:fixture").unwrap();
    let message = telegram
        .message(
            1,
            &event(json!({"document":{
                "file_id":"doc","file_name":"large.txt","file_size":MAX_ATTACHMENT_BYTES+1
            }})),
        )
        .unwrap()
        .unwrap();
    assert!(matches!(
        telegram.receive_attachment(&message).await,
        Err(Error::AttachmentLimit)
    ));
}
