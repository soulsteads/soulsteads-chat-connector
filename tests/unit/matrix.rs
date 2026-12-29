use super::*;
use crate::test_support::{Call, server};
use std::sync::mpsc::Receiver;

const ROOM: &str = "!room:localhost";
const ENCRYPTED: &str = "!encrypted:localhost";
const OUTSIDE: &str = "!outside:localhost";

fn ok(value: Value) -> (u16, &'static str, String) {
    (200, "", value.to_string())
}

fn event(event_id: &str, text: &str) -> Value {
    json!({
        "type":"m.room.message","event_id":event_id,"sender":"@human:remote",
        "content":{"msgtype":"m.text","body":text}
    })
}

fn next(calls: &Receiver<Call>) -> Call {
    let call = calls.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(
        call.headers
            .iter()
            .any(|s| s.eq_ignore_ascii_case("authorization: Bearer mock-secret"))
    );
    assert!(!call.request.contains("mock-secret"));
    call
}

#[tokio::test]
async fn exact_sync_checkpoint_and_two_reply_routes() {
    use crate::{access::ContextScope, commands::connector_fixture::*};
    let mut threaded = event(
        "$target",
        &format!("> <@quote:remote> quoted words\n\n{TEXT}"),
    );
    threaded["content"]["m.relates_to"] =
        json!({"rel_type":"m.thread","event_id":"$root","m.in_reply_to":{"event_id":"$prior"}});
    let mut edited = event("$edit", "edit, not a fresh prompt");
    edited["content"]["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$target"});
    let mut self_message = event("$self", "loop");
    self_message["sender"] = json!("@bot:localhost");
    let mut bad_thread = event("$bad", "no root");
    bad_thread["content"]["m.relates_to"] = json!({"rel_type":"m.thread", "event_id": "!room"});
    let (base, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        ok(
            json!({"next_batch":"s + /#?","rooms":{"join":{(ROOM):{"timeline":{"events":[event("$previous","old")]}}}}}),
        ),
        ok(json!({"next_batch":"s2","rooms":{
            "invite":{(ENCRYPTED):{"timeline":{"events":[event("$invite","ignore")]}}},
            "join":{
                (ROOM):{"timeline":{"limited":true,"events":[edited, self_message, bad_thread, threaded, event("$plain","hello")]}},
                (OUTSIDE):{"timeline":{"events":[event("$other","wrong room")]}}
            }
        }})),
        ok(json!([{"type":"m.room.name","state_key":"","content":{"name":"test"}}])),
        ok(json!([])),
        ok(json!({"event_id":"$thread-reply"})),
        ok(json!([])),
        ok(json!({"event_id":"$plain-reply"})),
    ]);
    let matrix = Matrix::connect(
        &format!("{base}/reverse-proxy/"),
        "mock-secret",
        [ROOM.into()],
    )
    .await
    .unwrap();
    assert_eq!(matrix.user_id(), "@bot:localhost");
    let start = matrix.sync(None).await.unwrap();
    assert!(start.messages.is_empty());
    assert!(start.limited_rooms.is_empty());
    assert_eq!(start.next_batch, "s + /#?");
    let batch = matrix.sync(Some(&start.next_batch)).await.unwrap();
    assert_eq!(batch.next_batch, "s2");
    assert_eq!(batch.limited_rooms, [ROOM]);
    assert_eq!(batch.messages.len(), 2);
    let thread = &batch.messages[0];
    assert_eq!(thread.provider(), Provider::Matrix);
    assert_eq!(thread.conversation_id(), ROOM);
    assert_eq!(thread.thread_id(), Some("$root"));
    assert_eq!(thread.sender_id(), "@human:remote");
    assert_eq!(thread.event_id(), "$target");
    assert_command(
        thread,
        Provider::Matrix,
        ROOM,
        ContextScope::Thread("$root"),
        "@human:remote",
    );
    assert_eq!(
        matrix
            .reply(thread, "@room unpinged")
            .await
            .unwrap()
            .message_id,
        "$thread-reply"
    );
    assert_eq!(
        matrix
            .reply(&batch.messages[1], "pong")
            .await
            .unwrap()
            .message_id,
        "$plain-reply"
    );
    assert_eq!(
        next(&calls).request.trim_end(),
        "GET /reverse-proxy/_matrix/client/v3/account/whoami HTTP/1.1"
    );
    for (initial, expected_limit) in [(true, 0), (false, MAX_TIMELINE)] {
        let sync = next(&calls);
        assert!(
            sync.request
                .starts_with("GET /reverse-proxy/_matrix/client/v3/sync?")
        );
        let target = sync.request.split_whitespace().nth(1).unwrap();
        let url = Url::parse(&format!("http://127.0.0.1{target}")).unwrap();
        let qs: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        if initial {
            assert!(!qs.contains_key("since"));
        } else {
            assert_eq!(qs["since"], "s + /#?");
        }
        let filter: Value = serde_json::from_str(&qs["filter"]).unwrap();
        assert_eq!(filter["room"]["rooms"], json!([ROOM]));
        assert_eq!(filter["room"]["timeline"]["limit"], expected_limit);
    }
    let mut transactions = vec![];
    assert!(next(&calls).request.trim_end().ends_with("/state HTTP/1.1"));
    for expected in [
        json!({"m.in_reply_to":{"event_id":"$target"},"rel_type":"m.thread","event_id":"$root","is_falling_back":false}),
        json!({"m.in_reply_to":{"event_id":"$plain"}}),
    ] {
        assert!(next(&calls).request.trim_end().ends_with("/state HTTP/1.1"));
        let reply = next(&calls);
        assert!(reply.request.starts_with(
            "PUT /reverse-proxy/_matrix/client/v3/rooms/!room:localhost/send/m.room.message/"
        ));
        let txn = reply
            .request
            .split_whitespace()
            .nth(1)
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap();
        transactions.push(uuid::Uuid::parse_str(txn).unwrap());
        assert_eq!(reply.body["m.relates_to"], expected);
        assert_eq!(
            reply.body["m.mentions"],
            json!({"user_ids":[],"room":false})
        );
    }
    assert_ne!(transactions[0], transactions[1]);
}

#[tokio::test]
async fn generic_response_provides_html_and_plain_fallback_in_the_same_thread() {
    use crate::Chat;
    let mut threaded = event("$target", "ping");
    threaded["content"]["m.relates_to"] =
        json!({"rel_type":"m.thread","event_id":"$root","m.in_reply_to":{"event_id":"$prior"}});
    let (origin, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        ok(
            json!({"next_batch":"since-2","rooms":{"join":{(ROOM):{"timeline":{"events":[threaded]}}}}}),
        ),
        ok(json!([])),
        ok(json!([])),
        ok(json!({"event_id":"$response"})),
    ]);
    let matrix = Matrix::connect(&origin, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    let batch = matrix.sync(Some("since-1")).await.unwrap();
    matrix
        .respond_quoted(&batch.messages[0], "**Ready** `BUILD_OK`")
        .await
        .unwrap();
    for name in ["whoami", "sync?", "/state ", "/state "] {
        assert!(next(&calls).request.contains(name));
    }
    let reply = next(&calls);
    assert_eq!(reply.body["format"], "org.matrix.custom.html");
    assert_eq!(reply.body["body"], "Ready BUILD_OK");
    assert_eq!(
        reply.body["formatted_body"],
        "<b>Ready</b> <code>BUILD_OK</code>"
    );
    assert_eq!(reply.body["m.relates_to"]["event_id"], "$root");
    assert_eq!(
        reply.body["m.relates_to"]["m.in_reply_to"]["event_id"],
        "$target"
    );
    assert_eq!(
        reply.body["m.mentions"],
        json!({"user_ids":[],"room":false})
    );
}

#[tokio::test]
async fn refuses_cross_instance_and_encrypted_replies_without_sending() {
    let crypto = json!([{"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}]);
    let (base, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        ok(json!({"next_batch":"s2","rooms":{"join":{
            (ROOM):{"timeline":{"events":[event("$one","regular")]}},
            (ENCRYPTED):{"timeline":{"events":[event("$two","never expose")]}}
        }}})),
        ok(crypto.clone()), // encrypted sorts before room
        ok(json!([])),
        ok(json!({"user_id":"@bot:localhost"})),
        ok(crypto),
    ]);
    let matrix = Matrix::connect(&base, "mock-secret", [ROOM.into(), ENCRYPTED.into()])
        .await
        .unwrap();
    let batch = matrix.sync(Some("s1")).await.unwrap();
    assert_eq!(batch.messages.len(), 1);
    assert_eq!(batch.messages[0].event_id(), "$one");
    let other = Matrix::connect(&base, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    assert_eq!(
        other.reply(&batch.messages[0], "no").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        matrix.reply(&batch.messages[0], "no").await,
        Err(Error::ProviderRejected)
    );
    for method in ["whoami", "sync?", "state", "state", "whoami", "state"] {
        let call = next(&calls);
        assert!(call.request.starts_with("GET "));
        assert!(call.request.contains(method));
    }
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn https_and_cursor_settings_fail_closed_and_no_redirect() {
    assert!(matches!(
        Matrix::connect("http://example.org", "mock-secret", [ROOM.into()]).await,
        Err(Error::Configuration)
    ));
    assert!(matches!(
        Matrix::connect("https://user@example.org", "mock-secret", [ROOM.into()]).await,
        Err(Error::Configuration)
    ));
    let (base, calls) = server(vec![(
        302,
        "Location: http://127.0.0.1:9/\r\n",
        "{}".into(),
    )]);
    assert!(matches!(
        Matrix::connect(&base, "mock-secret", [ROOM.into()]).await,
        Err(Error::Rejected(302))
    ));
    assert!(next(&calls).request.contains("whoami"));
    assert!(calls.try_recv().is_err());
    let (base, calls) = server(vec![ok(json!({"user_id":"@bot:localhost"}))]);
    let matrix = Matrix::connect(&base, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    assert_eq!(
        matrix.sync(Some("x\r\n")).await.unwrap_err(),
        Error::Configuration
    );
    assert!(next(&calls).request.contains("whoami"));
    assert!(calls.try_recv().is_err());
}

#[test]
fn legacy_fallback_does_not_strip_real_block_quote() {
    assert_eq!(
        without_reply_fallback(
            "> text

my response"
        ),
        "> text

my response"
    );
    assert_eq!(
        without_reply_fallback(
            "> <@alice:example.org> old

new"
        ),
        "new"
    );
    assert!(valid_id("$legacy/base64:+", '$'));
}

#[tokio::test]
async fn typing_never_broadens_a_matrix_thread_or_targets_encrypted_rooms() {
    use crate::{Typing, TypingOutcome};
    let (url, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        ok(json!({"user_id":"@bot:localhost"})),
        ok(json!([])),
        ok(json!({})),
        ok(json!([{"type":"m.room.encryption","content":{}}])),
    ]);
    let bot = Matrix::connect(&url, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    let other = Matrix::connect(&url, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    let mut threaded = event("$threaded", "ping");
    threaded["content"]["m.relates_to"] = json!({"rel_type":"m.thread","event_id":"$root"});
    let threaded = bot.message(ROOM, &threaded).unwrap();
    let room = bot.message(ROOM, &event("$plain", "ping")).unwrap();
    assert_eq!(other.typing(&room).await, Err(Error::WrongDestination));
    assert_eq!(bot.typing(&threaded).await, Ok(TypingOutcome::Unsupported));
    assert_eq!(bot.typing(&room).await, Ok(TypingOutcome::Sent));
    assert_eq!(bot.typing(&room).await, Err(Error::ProviderRejected));
    assert!(next(&calls).request.contains("/whoami "));
    assert!(next(&calls).request.contains("/whoami "));
    assert!(next(&calls).request.contains("/state "));
    let call = next(&calls);
    assert!(
        call.request
            .starts_with("PUT /_matrix/client/v3/rooms/!room:localhost/typing/@bot:localhost ")
    );
    assert_eq!(call.body, json!({"typing":true,"timeout":5000}));
    assert!(next(&calls).request.contains("/state "));
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn native_edit_replaces_only_the_app_event_and_preserves_its_thread() {
    use crate::{PostedReply, format::render};

    let mut threaded = event("$input", "ping");
    threaded["content"]["m.relates_to"] =
        json!({"rel_type":"m.thread","event_id":"$root","m.in_reply_to":{"event_id":"$prior"}});
    let (origin, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        ok(
            json!({"next_batch":"next","rooms":{"join":{(ROOM):{"timeline":{"events":[threaded]}}}}}),
        ),
        ok(json!([])),
        ok(json!([])),
        ok(json!({"event_id":"$edit"})),
        ok(
            json!([{"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}]),
        ),
    ]);
    let matrix = Matrix::connect(&origin, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    let batch = matrix.sync(Some("before")).await.unwrap();
    let incoming = &batch.messages[0];
    assert_eq!(incoming.thread_id(), Some("$root"));
    let reply = PostedReply::new(
        incoming,
        Receipt {
            message_id: "$app-reply".into(),
        },
    );
    let formatted = render(Provider::Matrix, "**Done**");
    assert!(matrix.supports_edits());
    matrix
        .edit_formatted(incoming, &reply, &formatted)
        .await
        .unwrap();
    assert_eq!(
        matrix.edit_formatted(incoming, &reply, &formatted).await,
        Err(Error::ProviderRejected)
    );
    for path in ["whoami", "sync?", "/state ", "/state "] {
        assert!(next(&calls).request.contains(path));
    }
    let edit = next(&calls);
    assert!(
        edit.request
            .starts_with("PUT /_matrix/client/v3/rooms/!room:localhost/send/m.room.message/")
    );
    assert_eq!(
        edit.body,
        json!({
            "msgtype":"m.text", "body":"* Done",
            "format":"org.matrix.custom.html","formatted_body":"* <b>Done</b>",
            "m.mentions":{"user_ids":[],"room":false},
            "m.relates_to":{"rel_type":"m.replace","event_id":"$app-reply"},
            "m.new_content":{
                "msgtype":"m.text","body":"Done",
                "format":"org.matrix.custom.html","formatted_body":"<b>Done</b>",
                "m.mentions":{"user_ids":[],"room":false}
            }
        })
    );
    assert!(next(&calls).request.contains("/state "));
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn native_file_reply_keeps_thread_and_download_stays_on_homeserver() {
    use crate::{Attachment, AttachmentChat};
    let mut file = event("$attachment", "picture.png");
    file["content"]["msgtype"] = json!("m.image");
    file["content"]["url"] = json!("mxc://remote.example/picture_media");
    file["content"]["m.relates_to"] =
        json!({"rel_type":"m.thread","event_id":"$root","m.in_reply_to":{"event_id":"$prior"}});
    let (base, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        ok(json!([])),
        (200, "", "fixture-png-bytes".into()),
        ok(json!([])),
        ok(json!({"content_uri":"mxc://localhost/file_media"})),
        ok(json!([])),
        ok(json!({"event_id":"$file-reply"})),
    ]);
    let connector = Matrix::connect(&base, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    let message = connector.message(ROOM, &file).unwrap();
    assert_eq!(message.text(), "");
    assert_eq!(message.thread_id(), Some("$root"));
    let attachment = connector
        .receive_attachment(&message)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attachment.filename(), "picture.png");
    assert_eq!(attachment.bytes(), b"fixture-png-bytes");

    // The common fixture decoder expects JSON for request bodies; the
    // attachment itself is an ordinary binary attachment carrying JSON.
    let artifact = Attachment::new("artifact.json", b"{\"ok\":true}".to_vec()).unwrap();
    assert_eq!(
        connector
            .reply_with_attachment(&message, "Summary", &artifact)
            .await
            .unwrap()
            .message_id,
        "$file-reply"
    );
    let _ = next(&calls); // whoami
    let _ = next(&calls); // state before download
    assert!(
        next(&calls)
            .request
            .starts_with("GET /_matrix/client/v1/media/download/remote.example/picture_media ")
    );
    let _ = next(&calls); // state before upload
    let upload = next(&calls);
    assert!(
        upload
            .request
            .starts_with("POST /_matrix/media/v3/upload?filename=artifact.json ")
    );
    assert_eq!(upload.body, json!({"ok":true}));
    let _ = next(&calls); // state before send
    let send = next(&calls);
    assert_eq!(send.body["msgtype"], "m.file");
    assert_eq!(send.body["filename"], "artifact.json");
    assert_eq!(send.body["body"], "Summary");
    assert_eq!(send.body["url"], "mxc://localhost/file_media");
    assert_eq!(
        send.body["m.relates_to"],
        json!({
            "rel_type":"m.thread", "event_id":"$root", "is_falling_back":false,
            "m.in_reply_to":{"event_id":"$attachment"}
        })
    );
}

#[tokio::test]
async fn native_reaction_choices_are_scoped_to_the_exact_unencrypted_prompt() {
    let mut threaded = event("$target", "configure");
    threaded["content"]["m.relates_to"] = json!({"rel_type":"m.thread","event_id":"$root"});
    let reaction = |event_id, actor, prompt, key| {
        json!({"type":"m.reaction","event_id":event_id,"sender":actor,
            "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":prompt,"key":key}}})
    };
    let valid = reaction("$click", "@human:remote", "$prompt", "1️⃣");
    let mut redacted = valid.clone();
    redacted["event_id"] = json!("$redacted");
    redacted["unsigned"]["redacted_because"] = json!({});
    let (base, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        ok(json!({"next_batch":"s1","rooms":{"join":{(ROOM):{"timeline":{"events":[threaded]}}}}})),
        ok(json!([])),
        ok(json!([])),
        ok(json!({"event_id":"$prompt"})),
        ok(json!([])),
        ok(json!({"event_id":"$seed"})),
        ok(json!({"next_batch":"s2","rooms":{"join":{
            (ROOM):{"timeline":{"events":[
                reaction("$foreign","@other:remote","$prompt","1️⃣"),
                reaction("$old","@human:remote","$other-prompt","1️⃣"),
                reaction("$unknown","@human:remote","$prompt","2️⃣"),
                reaction("$self","@bot:localhost","$prompt","1️⃣"),
                redacted,
                valid.clone(),
                event("$new","text still works"),
            ]}},
            (OUTSIDE):{"timeline":{"events":[valid.clone()]}}
        }}})),
        ok(json!([])),
        ok(json!({"next_batch":"s3","rooms":{"join":{(ROOM):{"timeline":{"events":[valid]}}}}})),
        ok(json!([{"type":"m.room.encryption"}])),
    ]);
    let matrix = Matrix::connect(&base, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    let first = matrix.sync(Some("s0")).await.unwrap();
    let target = &first.messages[0];
    let one = MatrixChoice {
        key: MatrixChoiceKey::One,
        label: "Fast",
    };
    assert!(matches!(
        matrix
            .reply_with_choices(target, "Choose", &[one, one])
            .await,
        Err(Error::Configuration)
    ));
    let menu = matrix
        .reply_with_choices(target, "Choose", &[one])
        .await
        .unwrap();
    assert_eq!(menu.prompt_event_id(), "$prompt");
    assert!(menu.failed_seeds().is_empty());

    next(&calls); // whoami
    let first_sync = next(&calls);
    assert!(!first_sync.request.contains("m.reaction"));
    next(&calls); // initial room state
    next(&calls); // prompt send state check
    let sent = next(&calls);
    assert!(sent.request.contains("/send/m.room.message/"));
    assert_eq!(sent.body["m.relates_to"]["event_id"], "$root");
    assert_eq!(
        sent.body["m.relates_to"]["m.in_reply_to"]["event_id"],
        "$target"
    );
    assert_eq!(sent.body["body"], "Choose\n\nChoose a reaction:\n1️⃣ Fast");
    assert_eq!(sent.body["m.mentions"]["room"], false);
    next(&calls); // seed state check
    let seed = next(&calls);
    assert!(seed.request.contains("/send/m.reaction/"));
    assert_eq!(
        seed.body,
        json!({"m.relates_to":{"rel_type":"m.annotation","event_id":"$prompt","key":"1️⃣"}})
    );

    let clicked = matrix
        .sync_with_choices(Some(&first.next_batch), &[&menu])
        .await
        .unwrap();
    assert_eq!(clicked.batch.next_batch, "s2");
    assert_eq!(clicked.batch.messages.len(), 1);
    assert_eq!(clicked.batch.messages[0].text(), "text still works");
    assert_eq!(
        clicked.selections,
        [MatrixChoiceSelection {
            event_id: "$click".into(),
            room_id: ROOM.into(),
            actor_id: "@human:remote".into(),
            prompt_event_id: "$prompt".into(),
            key: MatrixChoiceKey::One,
        }]
    );
    assert!(next(&calls).request.contains("m.reaction"));
    next(&calls); // receive state check
    let encrypted = matrix
        .sync_with_choices(Some(&clicked.batch.next_batch), &[&menu])
        .await
        .unwrap();
    assert!(encrypted.selections.is_empty());
    next(&calls); // sync
    next(&calls); // encrypted state check
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn approval_reactions_require_approval_grants_and_never_claim_the_decision() {
    use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};

    let mut thread = event("$request", "awaiting confirmation");
    thread["content"]["m.relates_to"] = json!({"rel_type":"m.thread","event_id":"$root"});
    let reaction = |event_id, actor, prompt, key| {
        json!({"type":"m.reaction","event_id":event_id,"sender":actor,
            "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":prompt,"key":key}}})
    };
    let yes = reaction("$yes", "@human:remote", "$approval", "✅");
    let no = reaction("$no", "@human:remote", "$approval", "❌");
    let mut removed = reaction("$removed", "@human:remote", "$approval", "✅");
    removed["unsigned"]["redacted_because"] = json!({});
    let (base, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        ok(json!({"next_batch":"s1","rooms":{"join":{(ROOM):{"timeline":{"events":[thread]}}}}})),
        ok(json!([])),
        ok(json!([])),
        ok(json!({"event_id":"$approval"})),
        ok(json!([])),
        ok(json!({"event_id":"$plus"})),
        ok(json!([])),
        ok(json!({"event_id":"$minus"})),
        ok(
            json!({"next_batch":"s2","rooms":{"join":{(ROOM):{"timeline":{"events":[yes.clone()]}}}}}),
        ),
        ok(
            json!({"next_batch":"s3","rooms":{"join":{(ROOM):{"timeline":{"events":[
                reaction("$foreign","@other:remote","$approval","✅"),
                reaction("$old","@human:remote","$other","✅"),
                reaction("$unknown","@human:remote","$approval","👍"),
                {"type":"m.room.redaction","event_id":"$redact","sender":"@human:remote","redacts":"$yes"},
                removed, yes.clone(), yes.clone()
            ]}}}}}),
        ),
        ok(json!([])),
        ok(
            json!({"next_batch":"s4","rooms":{"join":{(ROOM):{"timeline":{"events":[yes, no.clone(), event("$ordinary","still delivered")]}}}}}),
        ),
        ok(json!([])),
        ok(json!({"next_batch":"s5","rooms":{"join":{(ROOM):{"timeline":{"events":[no]}}}}})),
        ok(json!([])),
    ]);
    let matrix = Matrix::connect(&base, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    let first = matrix.sync(Some("s0")).await.unwrap();
    let target = &first.messages[0];
    let grant = AccessRule {
        provider: Provider::Matrix,
        conversation: ROOM,
        context: ContextScope::Thread("$root"),
        sender: SenderScope::Exact("@human:remote"),
        interaction: Interaction::Approval,
    };
    let approval_rules = [grant];
    let approval = AccessPolicy::new(&approval_rules);
    let command_rules = [AccessRule {
        interaction: Interaction::Command,
        ..grant
    }];
    let command = AccessPolicy::new(&command_rules);
    let wrong_context_rules = [AccessRule {
        context: ContextScope::Thread("$different"),
        ..grant
    }];
    let wrong_context = AccessPolicy::new(&wrong_context_rules);
    for denied in [&AccessPolicy::default(), &command, &wrong_context] {
        assert!(matches!(
            matrix
                .reply_with_approval_reactions(target, "Pending change", denied)
                .await,
            Err(Error::Authentication)
        ));
    }
    let menu = matrix
        .reply_with_approval_reactions(target, "Pending change", &approval)
        .await
        .unwrap();
    assert_eq!(menu.prompt_event_id(), "$approval");
    assert!(menu.failed_seeds().is_empty());
    let denied = matrix
        .sync_with_approval_reactions(Some("s1"), &[&menu], &command)
        .await
        .unwrap();
    assert_eq!(denied.batch.next_batch, "s2");
    assert!(denied.selections.is_empty());
    let admitted = matrix
        .sync_with_approval_reactions(Some("s2"), &[&menu], &approval)
        .await
        .unwrap();
    assert_eq!(admitted.batch.next_batch, "s3");
    assert!(admitted.batch.messages.is_empty());
    assert_eq!(admitted.selections.len(), 1);
    let first = &admitted.selections[0];
    assert_eq!(first.event_id(), "$yes");
    assert_eq!(first.prompt_event_id(), "$approval");
    assert_eq!(first.original_message().event_id(), "$request");
    assert_eq!(first.original_message().sender_id(), "@human:remote");
    assert_eq!(first.original_message().thread_id(), Some("$root"));
    assert_eq!(
        first.authorized_decision(&approval),
        Some(MatrixApprovalDecision::Approve)
    );
    assert_eq!(first.authorized_decision(&command), None);
    assert_eq!(first.authorized_decision(&wrong_context), None);
    assert_eq!(
        first.authorized_decision(&approval),
        Some(MatrixApprovalDecision::Approve)
    );
    let ambiguous = matrix
        .sync_with_approval_reactions(Some("s3"), &[&menu], &approval)
        .await
        .unwrap();
    assert_eq!(ambiguous.batch.next_batch, "s4");
    assert_eq!(ambiguous.batch.messages[0].text(), "still delivered");
    assert!(ambiguous.selections.is_empty());
    let denied_only = matrix
        .sync_with_approval_reactions(Some("s4"), &[&menu], &approval)
        .await
        .unwrap();
    assert_eq!(denied_only.batch.next_batch, "s5");
    assert_eq!(denied_only.selections.len(), 1);
    let second = &denied_only.selections[0];
    assert_eq!(second.event_id(), "$no");
    assert_eq!(
        second.authorized_decision(&approval),
        Some(MatrixApprovalDecision::Deny)
    );

    for _ in 0..4 {
        next(&calls);
    } // whoami, first sync/state, prompt state
    let prompt = next(&calls);
    assert_eq!(prompt.body["m.relates_to"]["event_id"], "$root");
    assert_eq!(
        prompt.body["m.relates_to"]["m.in_reply_to"]["event_id"],
        "$request"
    );
    next(&calls);
    assert_eq!(next(&calls).body["m.relates_to"]["key"], "✅");
    next(&calls);
    assert_eq!(next(&calls).body["m.relates_to"]["key"], "❌");
    assert!(!next(&calls).request.contains("m.reaction")); // revoked menu
    assert!(next(&calls).request.contains("m.reaction"));
    next(&calls); // state check
    for _ in 0..4 {
        next(&calls);
    } // ambiguous and deny-only wire sync/state
    assert!(calls.try_recv().is_err());
}

#[tokio::test]
async fn one_sync_preserves_messages_choices_and_approvals_in_timeline_order() {
    use crate::access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope};

    let reaction = |id, prompt, key| {
        json!({"type":"m.reaction","event_id":id,"sender":"@human:remote",
            "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":prompt,"key":key}}})
    };
    let payload = |next, limited, events| {
        ok(
            json!({"next_batch":next,"rooms":{"join":{(ROOM):{"timeline":{
               "limited":limited,"events":events
            }}}}}),
        )
    };
    let yes = reaction("$yes", "$approval", "✅");
    let choose = reaction("$choose", "$choices", "1️⃣");
    let (base, calls) = server(vec![
        ok(json!({"user_id":"@bot:localhost"})),
        payload("s1", false, vec![event("$request", "begin")]),
        ok(json!([])),
        ok(json!([])),
        ok(json!({"event_id":"$choices"})),
        ok(json!([])),
        ok(json!({"event_id":"$seedChoice"})),
        ok(json!([])),
        ok(json!({"event_id":"$approval"})),
        ok(json!([])),
        ok(json!({"event_id":"$seedYes"})),
        ok(json!([])),
        ok(json!({"event_id":"$seedNo"})),
        payload(
            "s2",
            true,
            vec![
                choose.clone(),
                event("$text", "ordinary text"),
                yes.clone(),
                yes.clone(),
            ],
        ),
        ok(json!([])),
        payload(
            "s3",
            false,
            vec![
                yes.clone(),
                choose.clone(),
                reaction("$no", "$approval", "❌"),
                event("$other", "still delivered"),
            ],
        ),
        ok(json!([])),
        payload("s4", false, vec![yes, choose]),
        ok(json!([])),
    ]);
    let matrix = Matrix::connect(&base, "mock-secret", [ROOM.into()])
        .await
        .unwrap();
    let first = matrix.sync(Some("s0")).await.unwrap();
    let origin = &first.messages[0];
    let rules = [AccessRule {
        provider: Provider::Matrix,
        conversation: ROOM,
        context: ContextScope::Main,
        sender: SenderScope::Exact("@human:remote"),
        interaction: Interaction::Approval,
    }];
    let policy = AccessPolicy::new(&rules);
    let choice = matrix
        .reply_with_choices(
            origin,
            "Pick",
            &[MatrixChoice {
                key: MatrixChoiceKey::One,
                label: "One",
            }],
        )
        .await
        .unwrap();
    let approval = matrix
        .reply_with_approval_reactions(origin, "Approve change", &policy)
        .await
        .unwrap();
    let mixed = matrix
        .sync_with_interactions(Some(&first.next_batch), &[&choice], &[&approval], &policy)
        .await
        .unwrap();
    assert_eq!(mixed.next_batch, "s2");
    assert_eq!(mixed.limited_rooms, [ROOM]);
    assert!(matches!(
        mixed.events.as_slice(),
        [MatrixInteraction::Choice(first), MatrixInteraction::Message(second), MatrixInteraction::Approval(third)]
            if first.event_id == "$choose" && second.event_id() == "$text"
                && third.event_id() == "$yes"
                && third.authorized_decision(&policy) == Some(MatrixApprovalDecision::Approve)
    ));
    let conflict = matrix
        .sync_with_interactions(Some(&mixed.next_batch), &[&choice], &[&approval], &policy)
        .await
        .unwrap();
    assert_eq!(conflict.next_batch, "s3");
    assert!(matches!(
        conflict.events.as_slice(),
        [MatrixInteraction::Choice(c), MatrixInteraction::Message(m)]
            if c.event_id == "$choose" && m.event_id() == "$other"
    ));
    let revoked = matrix
        .sync_with_interactions(
            Some(&conflict.next_batch),
            &[&choice],
            &[&approval],
            &AccessPolicy::default(),
        )
        .await
        .unwrap();
    assert_eq!(revoked.next_batch, "s4");
    assert!(matches!(
        revoked.events.as_slice(),
        [MatrixInteraction::Choice(c)] if c.event_id == "$choose"
    ));
    for _ in 0..13 {
        next(&calls);
    }
    for cursor in ["s1", "s2", "s3"] {
        let sync = next(&calls);
        assert!(sync.request.contains(&format!("since={cursor}")));
        assert!(sync.request.contains("m.reaction"));
        next(&calls); // room state, once per sync
    }
    assert!(calls.try_recv().is_err());
}

#[test]
fn permalink_escapes_event_segments_and_rejects_invalid_ids() {
    assert_eq!(
        event_permalink("!room:example.org", "$abc/part?#%+&").unwrap(),
        "https://matrix.to/#/!room:example.org/$abc%2Fpart%3F%23%25%2B%26"
    );
    assert_eq!(
        event_permalink("!r/é:example.org", "$x").unwrap(),
        "https://matrix.to/#/!r%2F%C3%A9:example.org/$x"
    );
    assert_eq!(
        event_permalink("!room:example.org", "$event").unwrap(),
        "https://matrix.to/#/!room:example.org/$event"
    );
    for (room, event) in [
        ("room", "$event"),
        ("!", "$event"),
        ("!room", "$"),
        ("!room", "$bad event"),
        ("!room", "$bad\nvalue"),
    ] {
        assert!(event_permalink(room, event).is_err());
    }
}
