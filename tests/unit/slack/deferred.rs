use super::*;

const KEY: [u8; 32] = [17; 32];

fn install(workspace: &str, app: &str) -> Slack {
    Slack::new(
        ["xoxb-", "fixture"].concat(),
        "test-signing-key",
        workspace,
        app,
    )
    .unwrap()
}

fn message(bot: &Slack, thread: bool) -> Message {
    let mut payload = fixture();
    if !thread {
        payload["event"]
            .as_object_mut()
            .unwrap()
            .remove("thread_ts");
    }
    let Ingress::Message(msg) = event(bot, payload).unwrap() else {
        panic!()
    };
    msg
}

#[tokio::test]
async fn saved_context_survives_a_new_process_and_credential_rotation() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let bot = install("T10", "A20");
    let main = message(&bot, false);
    let thread = message(&bot, true);
    let targets = [
        bot.seal_reply(&main, &KEY).unwrap(),
        bot.seal_reply_in_context(&main, &KEY).unwrap(),
        bot.seal_reply_in_context(&thread, &KEY).unwrap(),
    ];
    assert_ne!(targets[0], targets[1]);
    assert_eq!(targets[2], bot.seal_reply(&thread, &KEY).unwrap());
    drop(bot);
    let (origin, calls) = server(vec![
        (
            200,
            "",
            json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string()
        );
        3
    ]);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "slack::tests::deferred::restart_worker",
        ])
        .env("SLACK_FIXTURE_PORT", origin.rsplit_once(':').unwrap().1)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{}", targets.join("\n")).unwrap();
    assert!(child.wait().unwrap().success());
    for expected in [Some("168000.0002"), None, Some("168000.0001")] {
        let call = calls.recv().unwrap();
        assert!(call.request.starts_with("POST /api/chat.postMessage "));
        assert_eq!(call.body["channel"], "C40");
        assert_eq!(
            call.body.get("thread_ts"),
            expected.map(Value::from).as_ref()
        );
        assert_eq!(call.body["text"], "*Ready*");
        assert_eq!(call.body["mrkdwn"], true);
        assert_eq!(call.body["link_names"], false);
        assert_eq!(call.body["unfurl_links"], false);
    }
    assert_eq!(calls.iter().count(), 0);
}

#[tokio::test]
#[ignore = "spawned with loopback port and signed routes on stdin by the restart test"]
async fn restart_worker() {
    let port: u16 = std::env::var("SLACK_FIXTURE_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let mut bot = Slack::new(
        ["xoxb-", "rotated"].concat(),
        "rotated-fixture",
        "T10",
        "A20",
    )
    .unwrap();
    bot.origin = format!("http://127.0.0.1:{port}");
    for line in std::io::stdin().lines() {
        let receipt = bot
            .respond_to_sealed(&line.unwrap(), &KEY, "**Ready**")
            .await
            .unwrap();
        assert_eq!(receipt.message_id, "168000.0003");
    }
}

fn signed(payload: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(&KEY).unwrap();
    mac.update(payload.as_bytes());
    format!("{payload}.{:x}", mac.finalize().into_bytes())
}

#[tokio::test]
async fn rejects_wrong_installation_tampering_and_malformed_routes_before_io() {
    let mut bot = install("T10", "A20");
    let msg = message(&bot, true);
    let sealed = bot.seal_reply(&msg, &KEY).unwrap();
    let payload = "slack-reply-v1:T10:A20:C40:168000.0001:thread";
    assert_eq!(sealed, signed(payload));
    let (origin, calls) = server(vec![(
        200,
        "",
        json!({"ok":true,"channel":"C40","ts":"168000.0003"}).to_string(),
    )]);
    bot.origin = origin;
    for mut other in [install("T11", "A20"), install("T10", "A21")] {
        other.origin = bot.origin.clone();
        assert_eq!(other.seal_reply(&msg, &KEY), Err(Error::WrongDestination));
        assert_eq!(
            other.reply_to_sealed(&sealed, &KEY, "no").await,
            Err(Error::WrongDestination)
        );
    }
    assert_eq!(
        bot.reply_to_sealed(&sealed, &[0; 32], "no").await,
        Err(Error::Authentication)
    );
    for invalid in [
        sealed.replace("C40", "C41"),
        sealed.replace("thread", "main"),
        sealed.replace("0001", "0002"),
        "x".repeat(1024),
        payload.to_owned(),
        format!("{sealed}."),
    ] {
        assert_eq!(
            bot.reply_to_sealed(&invalid, &KEY, "no").await,
            Err(Error::Authentication)
        );
    }
    for invalid in [
        payload.replace("v1", "v2"),
        payload.replace("C40", "bad/route"),
        payload.replace("168000.0001", "bad"),
        payload.replace("thread", "broadcast"),
        format!("{payload}:extra"),
    ] {
        assert_eq!(
            bot.reply_to_sealed(&signed(&invalid), &KEY, "no").await,
            Err(Error::Payload)
        );
    }
    assert_eq!(
        bot.reply_to_sealed(&sealed, &KEY, "").await,
        Err(Error::TextLimit)
    );
    assert!(calls.try_recv().is_err());
    let receipt = bot.reply_to_sealed(&sealed, &KEY, "<@U50>").await.unwrap();
    assert_eq!(receipt.message_id, "168000.0003");
    let sent = calls.recv().unwrap();
    assert_eq!(sent.body["text"], "&lt;@U50&gt;");
    assert_eq!(sent.body["mrkdwn"], false);
    assert_eq!(sent.body["channel"], "C40");
    assert_eq!(sent.body["thread_ts"], "168000.0001");
    assert_eq!(calls.iter().count(), 0);
}
