use super::*;
use axum::{
    Json, Router, body::to_bytes, extract::Request, http::StatusCode, response::IntoResponse,
    routing::any,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[tokio::test]
async fn gateway_routes_joined_room_messages_and_threaded_delivery_over_real_http() {
    let syncs = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let sends = Arc::new(Mutex::new(Vec::<String>::new()));
    let lose_receipt = Arc::new(AtomicBool::new(false));
    let uploads = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let writes = writes.clone();
        let sends = sends.clone();
        let lose_receipt = lose_receipt.clone();
        let uploads = uploads.clone();
        move |request: Request| {
            let writes = writes.clone();
            let sends = sends.clone();
            let lose_receipt = lose_receipt.clone();
            let uploads = uploads.clone();
            let syncs = syncs.clone();
            async move {
                let path = request.uri().path().to_owned();
                if path.trim_end_matches('/').ends_with("/state/m.room.encryption") {
                    return (StatusCode::NOT_FOUND, Json(json!({"errcode":"M_NOT_FOUND","error":"plaintext fixture"}))).into_response();
                }
                if path.contains("/media/download/") {
                    assert_eq!(request.headers().get("authorization").unwrap(), "Bearer fixture");
                    writes.lock().unwrap().push((path, Value::Null));
                    return ([("content-type", "text/markdown")], "fixture contents\n").into_response();
                }
                let lost = || (StatusCode::BAD_GATEWAY, Json(json!({"errcode":"M_UNKNOWN","error":"fixture receipt lost"}))).into_response();
                if path.contains("/media/") && path.ends_with("/upload") {
                    assert_eq!(request.headers().get("authorization").unwrap(), "Bearer fixture");
                    assert_eq!(to_bytes(request.into_body(), 8192).await.unwrap(), "fixture upload");
                    uploads.fetch_add(1, Ordering::SeqCst);
                    if lose_receipt.swap(false, Ordering::SeqCst) {
                        return lost();
                    }
                    return Json(json!({"content_uri":"mxc://local/fixture-upload"})).into_response();
                }
                if path.contains("/send/") || path.contains("/typing/") || path.contains("/receipt/") {
                    assert_eq!(request.headers().get("authorization").unwrap(), "Bearer fixture");
                    let bytes = to_bytes(request.into_body(), 8192).await.unwrap();
                    let body: Value = serde_json::from_slice(&bytes).unwrap();
                    let is_send = path.contains("/send/");
                    if is_send {
                        sends.lock().unwrap().push(String::from_utf8(bytes.to_vec()).unwrap());
                    }
                    let mut writes = writes.lock().unwrap();
                    writes.push((path, body));
                    if is_send && lose_receipt.swap(false, Ordering::SeqCst) {
                        return lost();
                    }
                    return Json(if is_send { json!({"event_id":format!("$out-{}",writes.len())}) } else { json!({}) }).into_response();
                }
                Json(if path.ends_with("versions") {
                    json!({"versions":["v1.12"],"unstable_features":{}})
                } else if path.ends_with("whoami") {
                    assert_eq!(request.headers().get("authorization").unwrap(), "Bearer fixture");
                    json!({"user_id":"@bot:local","device_id":"FIXTURE"})
                } else if path.ends_with("/keys/upload") {
                    json!({"one_time_key_counts":{"signed_curve25519":50}})
                } else if path.ends_with("/keys/query") {
                    json!({"device_keys":{},"failures":{}})
                } else if path.contains("/media/") && path.ends_with("/config") {
                    json!({"m.upload.size":8192})
                } else if path.ends_with("joined_members") {
                    json!({"joined":{"@bot:local":{},"@alice:local":{}}})
                } else if path.ends_with("sync") {
                    let n = syncs.fetch_add(1, Ordering::SeqCst);
                    let reaction = match n {
                        0 => "$historical-reaction",
                        1 | 2 => "$incoming-reaction",
                        _ => "$after-unsubscribe",
                    };
                    json!({"next_batch":format!("batch-{n}"), "rooms":{"join":{"!room:local":{"state":{"events":[
                        {"type":"m.room.create","event_id":"$create","origin_server_ts":1,"state_key":"","sender":"@bot:local","content":{"creator":"@bot:local","room_version":"10"}},
                        {"type":"m.room.member","event_id":"$member","origin_server_ts":1,"state_key":"@bot:local","sender":"@bot:local","content":{"membership":"join"}}
                    ]},"timeline":{"events":[
                        reaction_event(reaction, "@alice:local", "$menu", "1️⃣"),
                        reaction_event("$self-reaction", "@bot:local", "$menu", "1️⃣"),
                        reaction_event("$oversized-reaction", "@alice:local", "$menu", &"x".repeat(65)),
                        reaction_event("$invalid-target", "@alice:local", "no-event-sigil", "1️⃣"),
                        reaction_event("$invalid-sender", "someone", "$menu", "1️⃣"),
                        {"type":"m.reaction","event_id":"$redacted-reaction","origin_server_ts":5,"sender":"@alice:local","content":{},"unsigned":{"redacted_because":{"type":"m.room.redaction","event_id":"$redaction","sender":"@alice:local","origin_server_ts":6,"redacts":"$redacted-reaction","content":{}}}},
                        {"type":"m.room.message","event_id":format!("$incoming-{n}"),"origin_server_ts":2,"sender":"@alice:local","content":{"msgtype":"m.text","body":"fixture input","m.relates_to":{"rel_type":"m.thread","event_id":"$root","m.in_reply_to":{"event_id":"$prior"},"is_falling_back":true}}},
                        {"type":"m.room.message","event_id":"$plain-file","origin_server_ts":3,"sender":"@alice:local","content":{"msgtype":"m.file","body":"file caption","filename":"test.md","url":"mxc://remote.example/fixture","info":{"mimetype":"text/markdown","size":17}}},
                        {"type":"m.room.message","event_id":"$encrypted-file","origin_server_ts":4,"sender":"@alice:local","content":{"msgtype":"m.file","body":"test.txt","url":"mxc://remote.example/not-allowed","file":{"url":"mxc://remote.example/encrypted","v":"v2","key":{"kty":"oct","key_ops":["encrypt","decrypt"],"alg":"A256CTR","k":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","ext":true},"iv":"AAAAAAAAAAAAAAAAAAAAAA","hashes":{"sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}}}
                    ],"limited":false},"ephemeral":{"events":[]},"account_data":{"events":[]}}}},"device_lists":{"changed":[],"left":[]},"device_one_time_keys_count":{"signed_curve25519":50}})
                } else {
                    json!({})
                }).into_response()
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let homeserver = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let storage = tempfile::tempdir().unwrap();
    let client = MatrixClient::open(GatewaySettings {
        homeserver: &homeserver,
        storage: storage.path(),
        token: Some(SessionToken::Explicit("fixture")),
        user_id: "",
        password: None,
        device_id: None,
        require_encryption: false,
    })
    .await
    .unwrap()
    .client;
    let (sender, mut incoming) = tokio::sync::mpsc::unbounded_channel();
    let subscription = client.on_room_message(move |room, message| {
        let sender = sender.clone();
        async move {
            sender.send((room, message)).unwrap();
        }
    });
    client.sync_once().await.unwrap();
    let (room, message) = incoming.try_recv().unwrap();
    assert_eq!(room.room_id(), "!room:local");
    assert_eq!(message.event_id.as_str(), "$incoming-0");
    assert_eq!(message.sender, "@alice:local");
    assert_eq!(message.body, "fixture input");
    assert!(!message.explicit_reply);
    let root = message.thread_root.unwrap();
    assert_eq!(root.as_str(), "$root");
    let mut files = std::collections::HashMap::new();
    for _ in 0..2 {
        let (_, message) = incoming.try_recv().unwrap();
        files.insert(message.event_id.to_string(), message.file.unwrap());
    }
    let plain = &files["$plain-file"];
    let encrypted = &files["$encrypted-file"];
    assert_eq!(
        (plain.filename(), plain.body()),
        ("test.md", "file caption")
    );
    assert_eq!(
        (encrypted.filename(), encrypted.body()),
        ("test.txt", "test.txt")
    );
    drop(subscription);
    let (reaction_sender, mut reactions) = tokio::sync::mpsc::unbounded_channel();
    let reaction_subscription = client.on_room_reaction(move |room, reaction| {
        let reaction_sender = reaction_sender.clone();
        async move {
            reaction_sender.send((room, reaction)).unwrap();
        }
    });
    client.sync_once().await.unwrap();
    assert!(incoming.try_recv().is_err());
    let (reaction_room, reaction) = reactions.try_recv().unwrap();
    assert_eq!(reaction_room.room_id(), "!room:local");
    assert_eq!(reaction.event_id.as_str(), "$incoming-reaction");
    assert_eq!(reaction.target.as_str(), "$menu");
    assert_eq!(reaction.sender.as_str(), "@alice:local");
    assert_eq!(reaction.key, "1️⃣");
    assert!(reactions.try_recv().is_err());
    client.sync_once().await.unwrap();
    assert!(reactions.try_recv().is_err(), "replayed event ID");
    drop(reaction_subscription);
    client.sync_once().await.unwrap();
    assert!(reactions.try_recv().is_err(), "dropped subscription");

    assert_eq!(room.joined_member_count().await.unwrap(), 2);
    client
        .set_typing(room.room_id(), true, 5_000)
        .await
        .unwrap();
    room.read_receipt(&message.event_id).await.unwrap();
    let sent = room
        .send_message(
            RoomMessageEventContent::text_plain("fixture reply"),
            Some(ThreadReply {
                root: &root,
                fallback: &message.event_id,
            }),
        )
        .await
        .unwrap();
    room.edit_message(
        &sent,
        RoomMessageEventContent::text_plain("fixture edit"),
        None,
    )
    .await
    .unwrap();
    assert!(matches!(
        room.download_text_file(encrypted).await,
        Err(TextFileError::Encrypted)
    ));
    let media = room.download_text_file(plain).await.unwrap();
    assert_eq!(media, "fixture contents\n");

    let direct = room
        .send_message(RoomMessageEventContent::notice_plain("> fixture"), None)
        .await
        .unwrap();
    room.edit_message(
        &direct,
        RoomMessageEventContent::notice_plain("> done"),
        None,
    )
    .await
    .unwrap();
    let rich = RoomMessageEventContent::notice_html("fixture 🧪\n  x", "<pre>x &amp; y</pre>")
        .add_mentions(Mentions::new());
    let threaded = room
        .send_message(
            rich.clone(),
            Some(ThreadReply {
                root: &root,
                fallback: &message.event_id,
            }),
        )
        .await
        .unwrap();
    room.edit_message(
        &threaded,
        rich,
        Some(ThreadReply {
            root: &root,
            fallback: &root,
        }),
    )
    .await
    .unwrap();

    {
        let writes = writes.lock().unwrap();
        assert_eq!(writes.len(), 9);
        assert!(writes[0].0.contains("/typing/"));
        assert_eq!(writes[0].1, json!({"typing":true,"timeout":5000}));
        assert!(
            writes[1].0.ends_with("/receipt/m.read/$incoming-0")
                || writes[1].0.ends_with("/receipt/m.read/%24incoming-0")
        );
        assert!(writes[2].0.contains("/send/m.room.message/"));
        assert_eq!(
            writes[2].1["m.relates_to"],
            json!({"rel_type":"m.thread","event_id":"$root","m.in_reply_to":{"event_id":"$incoming-0"},"is_falling_back":true})
        );
        assert_eq!(
            writes[3].1["m.relates_to"],
            json!({"rel_type":"m.replace","event_id":sent})
        );
        assert_eq!(writes[3].1["m.new_content"]["body"], "fixture edit");
        assert!(
            writes[4]
                .0
                .ends_with("/_matrix/client/v1/media/download/remote.example/fixture")
        );
        // Match actual body bytes. Apply the SDK's JSON map ordering to the fixed
        // legacy payloads: standalone builds sort keys, while the host preserves order.
        let expected = [
        r#"{"msgtype":"m.notice","body":"> fixture"}"#,
        r#"{"msgtype":"m.notice","body":"* > done","m.new_content":{"msgtype":"m.notice","body":"> done"},"m.relates_to":{"rel_type":"m.replace","event_id":"$out-6"}}"#,
        r#"{"msgtype":"m.notice","body":"fixture 🧪\n  x","format":"org.matrix.custom.html","formatted_body":"<pre>x &amp; y</pre>","m.relates_to":{"rel_type":"m.thread","event_id":"$root","m.in_reply_to":{"event_id":"$incoming-0"},"is_falling_back":true},"m.mentions":{}}"#,
        r#"{"msgtype":"m.notice","body":"* fixture 🧪\n  x","m.mentions":{},"format":"org.matrix.custom.html","formatted_body":"<pre>x &amp; y</pre>","m.relates_to":{"rel_type":"m.replace","event_id":"$out-8"},"m.new_content":{"msgtype":"m.notice","body":"fixture 🧪\n  x","m.mentions":{},"format":"org.matrix.custom.html","formatted_body":"<pre>x &amp; y</pre>","m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":true,"m.in_reply_to":{"event_id":"$root"}}}}"#,
    ].map(|body| serde_json::from_str::<Value>(body).unwrap().to_string());
        assert_eq!(&sends.lock().unwrap()[2..], &expected);
    }

    // The peer records each write as accepted before losing its receipt. A
    // replay would get a successful response, making the duplicate observable.
    lose_receipt.store(true, Ordering::SeqCst);
    let send = room
        .send_message(RoomMessageEventContent::text_plain("lost send"), None)
        .await;
    lose_receipt.store(true, Ordering::SeqCst);
    let edit = room
        .edit_message(
            &direct,
            RoomMessageEventContent::text_plain("lost edit"),
            None,
        )
        .await;
    lose_receipt.store(true, Ordering::SeqCst);
    let upload = room
        .send_attachment(
            "fixture.txt",
            "text/plain",
            b"fixture upload".to_vec(),
            None,
        )
        .await;
    let counts = (
        writes.lock().unwrap().len() - 9,
        uploads.load(Ordering::SeqCst),
    );
    assert_eq!(
        counts,
        (2, 1),
        "received room writes and media uploads after lost receipts"
    );
    assert!(matches!(send, Err(Error::Transport)));
    assert!(matches!(edit, Err(Error::Transport)));
    assert!(matches!(upload, Err(Error::Transport)));

    assert!(matches!(
        room.send_reaction(&reaction.target, "\n").await,
        Err(Error::Payload)
    ));
    let sent = room.send_reaction(&reaction.target, "1️⃣").await.unwrap();
    assert_eq!(sent.as_str(), "$out-12");
    {
        let writes = writes.lock().unwrap();
        assert_eq!(writes.len(), 12);
        assert!(writes[11].0.contains("/send/m.reaction/"));
        assert_eq!(
            writes[11].1,
            json!({"m.relates_to":{"rel_type":"m.annotation","event_id":"$menu","key":"1️⃣"}})
        );
    }
    peer.abort();
}

fn reaction_event(event_id: &str, sender: &str, target: &str, key: &str) -> Value {
    json!({
        "type":"m.reaction", "event_id":event_id, "origin_server_ts":5, "sender":sender,
        "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":target,"key":key}}
    })
}
