use super::*;

mod wire;

fn parsed(content: Value, bot: Option<&str>) -> Option<RoomMessage> {
    let event = json!({"type":"m.room.message","event_id":"$event","sender":"@alice:local","origin_server_ts":1,"content":content});
    normalize_room_message(Raw::from_json_string(event.to_string()).unwrap(), bot)
}

#[test]
fn invalid_optional_mentions_do_not_obscure_the_valid_sender_or_thread() {
    let mut content = json!({"msgtype":"m.text","body":"exact @host:~/path$ text","m.mentions":{"user_ids":["@host:~/path$","@bot:local"]},"m.relates_to":{"rel_type":"m.thread","event_id":"$root"}});
    let message = parsed(content.clone(), Some("@bot:local")).unwrap();
    assert_eq!(message.sender, "@alice:local");
    assert_eq!(message.event_id.as_str(), "$event");
    assert_eq!(message.body, "exact @host:~/path$ text");
    assert_eq!(message.thread_root.unwrap().as_str(), "$root");
    assert!(message.mentioned_bot);
    content["m.mentions"]["user_ids"] = json!(["@host:~/path$"]);
    assert!(!parsed(content, Some("@bot:local")).unwrap().mentioned_bot);
}

#[test]
fn validates_event_identity_and_preserves_ruma_relation_fallback() {
    let base = json!({"type":"m.room.message","event_id":"$event","sender":"@alice:local","origin_server_ts":1,"content":{"msgtype":"m.text","body":"unchanged","m.mentions":{"user_ids":["@host:~/path$"]}}});
    for field in ["sender", "event_id"] {
        let mut event = base.clone();
        event[field] = json!("invalid");
        assert!(
            normalize_room_message(Raw::from_json_string(event.to_string()).unwrap(), None)
                .is_none()
        );
    }
    let mut content = base["content"].clone();
    content["m.relates_to"] = json!({"rel_type":"m.thread","event_id":"invalid"});
    let message = parsed(content, Some("@bot:local")).unwrap();
    assert!(message.thread_root.is_none());
    assert_eq!(message.body, "unchanged");
    assert!(!message.mentioned_bot);
}

#[test]
fn replacements_are_excluded_but_asterisk_text_and_explicit_replies_are_not() {
    for target in ["$root", "$followup"] {
        let content = json!({"msgtype":"m.text","body":"* Correct the label","m.new_content":{"msgtype":"m.text","body":"Correct the label"},"m.relates_to":{"rel_type":"m.replace","event_id":target}});
        assert!(parsed(content, None).is_none());
    }
    for (relation, expected_root, explicit_reply) in [
        (Value::Null, None, false),
        (json!({"m.in_reply_to":{"event_id":"$reply"}}), None, true),
        (
            json!({"rel_type":"m.thread", "event_id":"$raw-root", "is_falling_back":true, "m.in_reply_to":{"event_id":"$latest"}}),
            Some("$raw-root"),
            false,
        ),
    ] {
        let mut content = json!({"msgtype":"m.text", "body":"* ordinary text"});
        if !relation.is_null() {
            content["m.relates_to"] = relation;
        }
        let message = parsed(content, None).unwrap();
        assert_eq!(message.body, "* ordinary text");
        assert_eq!(
            message.thread_root.as_ref().map(|id| id.as_str()),
            expected_root
        );
        assert_eq!(message.explicit_reply, explicit_reply);
    }
}

#[cfg(feature = "matrix-native-encryption")]
#[tokio::test]
async fn crypto_device_key_and_sync_cursor_survive_reopening_the_same_store() {
    use axum::{Json, Router, extract::Request, routing::any};
    use std::sync::{Arc, Mutex};
    let sync_queries = Arc::new(Mutex::new(Vec::new()));
    let server = {
        let sync_queries = sync_queries.clone();
        Router::new().fallback(any(move |request: Request| {
            let sync_queries = sync_queries.clone();
            async move {
                let uri = request.uri();
                Json(if uri.path().ends_with("versions") {
                    json!({"versions":["v1.12"],"unstable_features":{}})
                } else if uri.path().ends_with("whoami") {
                    assert_eq!(request.headers().get("authorization").unwrap(), "Bearer fixture");
                    json!({"user_id":"@bot:local","device_id":"FIXTURE"})
                } else if uri.path().ends_with("/keys/upload") {
                    json!({"one_time_key_counts":{"signed_curve25519":50}})
                } else if uri.path().ends_with("sync") {
                    sync_queries.lock().unwrap().push(uri.query().unwrap_or("").to_owned());
                    json!({"next_batch":"original-cursor","rooms":{},"device_lists":{"changed":[],"left":[]},"device_one_time_keys_count":{"signed_curve25519":50}})
                } else {
                    json!({})
                })
            }
        }))
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let homeserver = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let storage = tempfile::tempdir().unwrap();
    let reopen = || GatewaySettings {
        homeserver: &homeserver,
        storage: storage.path(),
        token: Some(SessionToken::Explicit("fixture")),
        user_id: "@configured:local",
        password: None,
        device_id: None,
        require_encryption: true,
    };
    let key = {
        let opened = MatrixClient::open(reopen()).await.unwrap();
        assert!(opened.login_token.is_none());
        let client = opened.client;
        assert_eq!(client.user_id(), Some("@bot:local"));
        assert_eq!(client.device_id(), Some("FIXTURE"));
        assert!(!client.has_sync_cursor().await.unwrap());
        assert_eq!(
            client.sync_once().await.unwrap().next_batch,
            "original-cursor"
        );
        client.0.encryption().ed25519_key().await.unwrap()
    };
    let client = MatrixClient::open(reopen()).await.unwrap().client;
    assert!(client.has_sync_cursor().await.unwrap());
    assert_eq!(client.0.encryption().ed25519_key().await.unwrap(), key);
    client.sync_once().await.unwrap();
    let queries = sync_queries.lock().unwrap();
    assert_eq!(queries.len(), 2);
    assert!(!queries[0].contains("since="));
    assert!(
        queries[1]
            .split('&')
            .any(|arg| arg == "since=original-cursor")
    );
    peer.abort();
}

#[test]
fn sdk_neutral_text_builds_content_and_validates_thread() {
    let text = MatrixText {
        body: "hello",
        html: Some("<b>hello</b>"),
        notice: true,
        suppress_mentions: true,
    };
    let content = serde_json::to_value(text.content()).unwrap();
    assert_eq!(content["msgtype"], "m.notice");
    assert_eq!(content["body"], "hello");
    assert_eq!(content["formatted_body"], "<b>hello</b>");
    assert!(content.get("m.mentions").is_some());
    assert!(
        text_thread(Some(MatrixTextThread {
            root: "bad",
            fallback: "$ok"
        }))
        .is_err()
    );
    let ids = text_thread(Some(MatrixTextThread {
        root: "$root",
        fallback: "$reply",
    }))
    .unwrap()
    .unwrap();
    let edit = replacement_content(
        &"$target".try_into().unwrap(),
        text.content(),
        Some(ThreadReply {
            root: &ids.0,
            fallback: &ids.1,
        }),
    )
    .unwrap();
    assert_eq!(edit["m.relates_to"]["event_id"], "$target");
    assert_eq!(
        edit["m.new_content"]["m.relates_to"]["m.in_reply_to"]["event_id"],
        "$reply"
    );
}
