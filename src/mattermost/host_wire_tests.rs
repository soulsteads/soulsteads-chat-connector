use super::{
    super::{
        HOST_CALLBACK_MAX_BYTES, HostConversation, HostPicker, HostSlashForm,
        host_attachments::HostPostedFiles,
    },
    HostPosted,
};
use crate::Error;
use serde_json::{Value, json};

const FILE: &str = "abcdefghijklmnopqrstuvwxyz";
const OTHER_FILE: &str = "bcdefghijklmnopqrstuvwxyza";

fn packet(post: Value) -> Value {
    json!({"event":"posted","data":{"channel_type":"D","post":post}})
}

#[tokio::test]
async fn host_socket_refreshes_keepalive_while_receiving_events() {
    use super::{Frame, HostSocket, HostSocketEvent};
    use futures_util::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio::{net::TcpListener, time::timeout};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        assert!(matches!(ws.next().await.unwrap().unwrap(), Frame::Text(_)));
        ws.send(json!({"seq_reply":1,"status":"OK"}).to_string().into())
            .await
            .unwrap();
        assert_eq!(
            ws.next().await.unwrap().unwrap(),
            Frame::Ping(Vec::new().into())
        );
        ws.flush().await.unwrap();
        ws.send(json!({"event":"posted"}).to_string().into())
            .await
            .unwrap();
    });
    timeout(Duration::from_secs(5), async {
        let mut wire = HostSocket::connect(&site, "fixture").await.unwrap();
        assert!(matches!(wire.next_event().await.unwrap(), HostSocketEvent::Authenticated));
        wire.keepalive.reset_immediately();
        assert!(matches!(wire.next_event().await.unwrap(), HostSocketEvent::Pong));
        assert!(matches!(wire.next_event().await.unwrap(), HostSocketEvent::Frame(frame) if frame["event"] == "posted"));
        peer.await.unwrap();
    })
    .await
    .unwrap();
}

#[test]
fn posted_decodes_both_wire_shapes_without_normalizing_host_facts() {
    let post = json!({
        "id":"fixture-post", "channel_id":"fixture-channel", "user_id":"fixture-actor",
        "root_id":"", "message":"  @agent café\n", "type":"custom_fixture",
        "delete_at":1, "props":{"from_bot":true},
    });
    for wire in [post.clone(), json!(post.to_string())] {
        let frame = packet(wire);
        let parsed = HostPosted::decode(&frame).unwrap();
        assert_eq!(parsed.post_id.as_deref(), Some("fixture-post"));
        assert_eq!(parsed.channel_id.as_deref(), Some("fixture-channel"));
        assert_eq!(parsed.user_id.as_deref(), Some("fixture-actor"));
        assert_eq!(parsed.root_id.as_deref(), Some(""));
        assert_eq!(parsed.message, "  @agent café\n");
        assert_eq!(parsed.post_type.as_deref(), Some("custom_fixture"));
        assert_eq!(parsed.channel_type.as_deref(), Some("D"));
    }
    let mut frame = packet(json!({"channel_id":"fixture-channel","message":37,"type":false}));
    frame["data"]["channel_type"] = json!(true);
    let parsed = HostPosted::decode(&frame).unwrap();
    assert_eq!(parsed.root_id, None);
    assert_eq!(parsed.channel_type, None);
    assert_eq!(parsed.post_type, None);
    assert!(parsed.message.is_empty());
    frame["broadcast"]["channel_id"] = json!("different-channel");
    assert!(HostPosted::decode(&frame).is_none());
    frame["broadcast"]["channel_id"] = json!("");
    assert!(HostPosted::decode(&frame).is_some());
    frame["event"] = json!("post_edited");
    assert!(HostPosted::decode(&frame).is_none());
    for bad in [json!("not JSON"), json!("[]"), json!([]), Value::Null] {
        assert!(HostPosted::decode(&packet(bad)).is_none());
    }
}

#[test]
fn posted_files_preserve_order_multiplicity_and_invalid_positions() {
    let files = |post| HostPosted::decode(&packet(post)).unwrap().files;
    for post in [
        json!({}),
        json!({"file_ids": []}),
        json!({"file_ids": FILE}),
        json!({"file_ids": null}),
    ] {
        assert_eq!(files(post), HostPostedFiles::None);
    }
    assert_eq!(
        files(json!({"file_ids": [OTHER_FILE, 42, FILE, OTHER_FILE]})),
        HostPostedFiles::Ids(vec![
            Some(OTHER_FILE.into()),
            None,
            Some(FILE.into()),
            Some(OTHER_FILE.into()),
        ])
    );
    assert_eq!(
        files(json!({"file_ids": ["../file"]})),
        HostPostedFiles::Ids(vec![None])
    );
    assert_eq!(
        files(json!({"file_ids": vec![FILE; 5]})),
        HostPostedFiles::TooMany
    );
}

#[test]
fn slash_accessors_preserve_absence_and_provider_decoding() {
    let form = HostSlashForm::decode(b"command=%2Fmessaging_help&root_id=&user_id=u&channel_id=c&team_id=t&text=a+b&trigger_id=trigger-1&token=fixture&response_url=foo&response_url=bar").unwrap();
    assert_eq!(form.command().unwrap(), "/messaging_help");
    assert_eq!(form.root_id().unwrap(), "");
    assert_eq!(form.user_id().unwrap(), "u");
    assert_eq!(form.channel_id().unwrap(), "c");
    assert_eq!(form.team_id().unwrap(), "t");
    assert_eq!(form.text().unwrap(), "a b");
    assert_eq!(form.trigger().unwrap(), "trigger-1");
    assert!(
        form.authenticate(Some("tOkEn fixture"), |token| token == "fixture")
            .is_ok()
    );
    assert!(matches!(form.field("response_url"), Err(Error::Payload)));
    let missing = HostSlashForm::decode(b"ignored=").unwrap();
    assert!(matches!(missing.root_id(), Err(Error::Payload)));
    assert!(matches!(missing.text(), Err(Error::Payload)));
    assert!(matches!(
        missing.authenticate(None, |_| true),
        Err(Error::Payload)
    ));
    assert!(HostSlashForm::decode(b"root_id=&root%5Fid=other").is_err());
    let exact = vec![b'x'; HOST_CALLBACK_MAX_BYTES];
    assert!(HostSlashForm::decode(&exact).is_ok());
    assert!(HostSlashForm::decode(&vec![b'x'; HOST_CALLBACK_MAX_BYTES + 1]).is_err());
}

#[test]
fn typed_private_picker_serializes_only_wire_text_and_opaque_choice() {
    let options = [
        HostPicker::option("✓ First", "choice0"),
        HostPicker::option("Other", "choice1"),
    ];
    let body = HostPicker {
        text: "Select a fixture model",
        fallback: "Choose a model",
        id: "fixturemodel",
        label: "Model",
        options: &options,
        callback: "https://private.invalid/action",
        menu: "fixture-menu",
        root: "fixture-root",
    }
    .render();
    assert_eq!(
        body,
        json!({
            "response_type": "ephemeral", "skip_slack_parsing": true, "text": "Select a fixture model",
            "attachments": [{"fallback":"Choose a model","actions":[{
                "id":"fixturemodel","type":"select","name":"Model",
                "options":[{"text":"✓ First","value":"choice0"},{"text":"Other","value":"choice1"}],
                "integration":{"url":"https://private.invalid/action","context":{"menu":"fixture-menu","root":"fixture-root"}}
            }]}]
        })
    );
}

#[test]
fn callback_scope_requires_canonical_ids_and_preserves_main_and_thread() {
    for root in ["", FILE] {
        let raw = format!("user_id={FILE}&channel_id={OTHER_FILE}&root_id={root}");
        let slash = HostSlashForm::decode(raw.as_bytes()).unwrap();
        assert_eq!(
            slash.conversation().unwrap(),
            HostConversation {
                user: FILE,
                channel: OTHER_FILE,
                root
            }
        );
    }
    for raw in [
        format!("user_id={FILE}&channel_id={OTHER_FILE}"),
        format!("user_id={FILE}&channel_id={OTHER_FILE}&root_id=invalid"),
        format!("user_id=invalid&channel_id={OTHER_FILE}&root_id={FILE}"),
        format!("user_id={FILE}&channel_id=invalid&root_id={FILE}"),
    ] {
        assert!(
            HostSlashForm::decode(raw.as_bytes())
                .unwrap()
                .conversation()
                .is_err()
        );
    }
}
