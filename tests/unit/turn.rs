use super::*;
use crate::{ChatOperation, Destination, Provider};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

struct Fake {
    edits: bool,
    fail_post: AtomicBool,
    fail_edit: AtomicBool,
    wire: Mutex<Vec<(&'static str, String)>>,
}

impl Fake {
    fn new(edits: bool) -> Self {
        Self {
            edits,
            fail_post: false.into(),
            fail_edit: false.into(),
            wire: Mutex::default(),
        }
    }

    fn writes(&self, action: &str) -> usize {
        self.wire
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| *op == action)
            .count()
    }

    fn record(&self, action: &'static str, data: &str) {
        self.wire.lock().unwrap().push((action, data.into()));
    }
}

impl Chat for Fake {
    fn respond<'a>(&'a self, _: &'a Message, text: &'a str) -> ChatOperation<'a, Receipt> {
        Box::pin(async move {
            self.record("reply", text);
            Ok(Receipt {
                message_id: "final".into(),
            })
        })
    }

    fn show_tool<'a>(
        &'a self,
        _: &'a Message,
        _: &'a str,
        _: ToolStatus,
        _: ToolPreview<'a>,
    ) -> ChatOperation<'a, Receipt> {
        Box::pin(std::future::ready(Err(Error::Unsupported)))
    }

    fn indicate_typing<'a>(&'a self, _: &'a Message) -> ChatOperation<'a, TypingOutcome> {
        Box::pin(std::future::ready(Ok(TypingOutcome::Unsupported)))
    }

    fn supports_tool_edits(&self) -> bool {
        self.edits
    }

    fn post_tool_page<'a>(
        &'a self,
        to: &'a Message,
        text: &'a FormattedText,
    ) -> ChatOperation<'a, PostedReply> {
        Box::pin(async move {
            self.record("post", text.body());
            if self.fail_post.load(Ordering::Relaxed) {
                return Err(Error::Transport);
            }
            Ok(PostedReply::new(
                to,
                Receipt {
                    message_id: "44".into(),
                },
            ))
        })
    }

    fn replace_tool_page<'a>(
        &'a self,
        to: &'a Message,
        posted: &'a PostedReply,
        text: &'a FormattedText,
    ) -> ChatOperation<'a, ()> {
        Box::pin(async move {
            posted.validate(to)?;
            assert_eq!(posted.message_id(), "44");
            self.record("edit", text.body());
            if self.fail_edit.load(Ordering::Relaxed) {
                return Err(Error::Transport);
            }
            Ok(())
        })
    }
}

fn incoming() -> Message {
    Message {
        provider: Provider::Telegram,
        event_id: "12".into(),
        sender_id: "88".into(),
        conversation_id: "-100".into(),
        thread_id: Some("8".into()),
        text: "go".into(),
        destination: Box::new(Destination::Telegram {
            bot: "10".into(),
            chat: -100,
            message: 12,
            topic: Some(8),
            attachment: None,
        }),
    }
}

#[cfg(feature = "teams")]
#[test]
fn multipart_teams_preserves_wire_text_and_respects_the_turn_buffer() {
    let text = "x".repeat(super::MAX_BUFFERED_REPLY);
    assert_eq!(plan_parts(Provider::Teams, &text).unwrap(), [text.as_str()]);
    assert_eq!(
        plan_parts(Provider::Teams, &(text + "x")),
        Err(Error::TextLimit)
    );
}

#[test]
fn multipart_preserves_markdown_blocks_and_accounts_for_wire_expansion() {
    for (provider, limit) in [
        (Provider::Telegram, 4096),
        (Provider::WhatsApp, 4096),
        (Provider::Discord, 2000),
        (Provider::Slack, 4000),
        (Provider::Matrix, 4000),
        (Provider::Mattermost, 4000),
    ] {
        let prefix = "word ".repeat(limit / 5);
        let block = "```rust\nlet x = 3;\n\nlet y = 4;\n```";
        let answer = format!("{prefix}\n\n{block}");
        let parts =
            plan_parts(provider, &answer).unwrap_or_else(|err| panic!("{provider:?}: {err}"));
        assert_eq!(parts.len(), 2, "{provider:?}");
        assert_eq!(parts.concat(), answer);
        assert_eq!(parts[1].trim(), block);
        let long = "x".repeat(limit + 1);
        assert_eq!(plan_parts(provider, &long).unwrap().concat(), long);
    }
    let escaped = "x& ".repeat(1000);
    let parts = plan_parts(Provider::Slack, &escaped).unwrap();
    assert!(parts.len() > 1);
    assert_eq!(parts.concat(), escaped);
    assert!(parts.iter().all(|s| {
        format::render(Provider::Slack, s)
            .body()
            .encode_utf16()
            .count()
            <= 4000
    }));
    assert_eq!(plan_parts(Provider::Web, "test"), Err(Error::Unsupported));
}

#[tokio::test]
async fn multipart_preflights_before_sending_and_allows_a_shorter_answer() {
    let connector = Fake::new(true);
    let message = incoming();
    let mut turn = Turn::new(&connector, &message, ToolDisplay::default());
    let answer = format!("intro\n\n```\n{}\n```", "x".repeat(4100));
    assert!(matches!(
        turn.finish_in_parts(&answer).await,
        Err(Error::TextLimit)
    ));
    assert_eq!(connector.writes("reply"), 0);
    turn.finish_in_parts("**shorter**").await.unwrap();
    assert_eq!(connector.writes("reply"), 1);
}

#[tokio::test]
async fn repeated_call_updates_one_page_with_literal_command_and_no_output() {
    let connector = Fake::new(true);
    let message = incoming();
    let mut turn = Turn::new(&connector, &message, ToolDisplay::default());
    let start = || {
        let mut tool = ToolUpdate::new("shell-1", "exec_command", ToolStatus::Running);
        tool.command = Some("cargo check --locked\nprintf second line");
        tool.input = Some("INTERNAL_PARAM");
        tool.output = Some("PRIVATE_STDOUT");
        tool
    };
    turn.handle(AgentEvent::Tool(start())).await.unwrap();
    turn.handle(AgentEvent::Tool(start())).await.unwrap();
    assert_eq!(connector.writes("post"), 1);
    assert_eq!(connector.writes("edit"), 0);

    let mut done = ToolUpdate::new("shell-1", "exec_command", ToolStatus::Completed);
    done.exit_code = Some(1);
    turn.handle(AgentEvent::Tool(done)).await.unwrap();
    assert_eq!(connector.writes("edit"), 1);
    assert!(matches!(
        turn.handle(AgentEvent::Final("Conclusion")).await.unwrap(),
        TurnDelivery::Finished {
            reply: Some(_),
            activity_error: None
        }
    ));
    assert_eq!(connector.writes("reply"), 1);
    assert!(matches!(
        turn.handle(AgentEvent::Final("second")).await,
        Err(Error::TurnClosed)
    ));

    let wire = connector.wire.lock().unwrap();
    assert!(wire[1].1.contains("failed"));
    for (_, rendered) in &wire[..2] {
        assert!(rendered.contains("<code>cargo check --locked…</code>"));
        assert!(!rendered.contains("PRIVATE_STDOUT"));
        assert!(!rendered.contains("INTERNAL_PARAM"));
        assert!(!rendered.contains("printf"));
    }
}

#[tokio::test]
async fn no_edit_connector_flushes_one_page_at_end_with_only_selected_output() {
    let connector = Fake::new(false);
    let message = incoming();
    let mut turn = Turn::new(
        &connector,
        &message,
        ToolDisplay {
            commands: false,
            inputs: false,
            outputs: true,
        },
    );
    for id in ["first", "second"] {
        let mut update = ToolUpdate::new(id, "exec_command", ToolStatus::Running);
        update.repeat_group = Some("same");
        update.command = Some("ssh PRIVATE_HOST");
        update.input = Some("PRIVATE_ARGS");
        update.output = Some("approved_text *literal*");
        turn.handle(AgentEvent::Tool(update)).await.unwrap();
    }
    assert!(connector.wire.lock().unwrap().is_empty());
    assert!(matches!(
        turn.handle(AgentEvent::Interrupted).await.unwrap(),
        TurnDelivery::Finished {
            reply: None,
            activity_error: None
        }
    ));
    let wire = connector.wire.lock().unwrap();
    assert_eq!(wire.len(), 1);
    assert!(wire[0].1.contains("incomplete") && wire[0].1.contains("(2x)"));
    assert!(wire[0].1.contains("approved_text *literal*"));
    assert!(!wire[0].1.contains("PRIVATE_"));
}

#[tokio::test]
async fn uncertain_posts_and_failed_edits_never_create_another_notice() {
    let message = incoming();
    for fail_post in [true, false] {
        let connector = Fake::new(true);
        connector.fail_post.store(fail_post, Ordering::Relaxed);
        connector.fail_edit.store(!fail_post, Ordering::Relaxed);
        let mut turn = Turn::new(&connector, &message, ToolDisplay::default());
        let first = turn
            .handle(AgentEvent::Tool(ToolUpdate::new(
                "a",
                "read",
                ToolStatus::Running,
            )))
            .await;
        assert_eq!(first.is_err(), fail_post);
        let second = turn
            .handle(AgentEvent::Tool(ToolUpdate::new(
                "a",
                "read",
                ToolStatus::Completed,
            )))
            .await;
        assert_eq!(second.is_err(), !fail_post);
        turn.handle(AgentEvent::Tool(ToolUpdate::new(
            "b",
            "write",
            ToolStatus::Running,
        )))
        .await
        .unwrap();
        turn.handle(AgentEvent::Final("still one reply"))
            .await
            .unwrap();
        assert_eq!(connector.writes("post"), 1);
        assert_eq!(connector.writes("edit"), usize::from(!fail_post));
        assert_eq!(connector.writes("reply"), 1);
    }
}

#[test]
fn posted_reply_is_bound_to_private_installation_even_if_visible_ids_match() {
    let original = incoming();
    let mut other = incoming();
    let Destination::Telegram { bot, .. } = other.destination.as_mut() else {
        panic!("expected Telegram");
    };
    *bot = "20".into();
    let posted = PostedReply::new(
        &original,
        Receipt {
            message_id: "44".into(),
        },
    );
    assert_eq!(posted.validate(&original), Ok(()));
    assert_eq!(posted.validate(&other), Err(Error::WrongDestination));
}

#[cfg(feature = "acp")]
#[tokio::test]
async fn acp_tool_updates_use_the_provider_dialect_and_keep_raw_data_private() {
    use serde_json::json;
    for provider in [
        Provider::Telegram,
        Provider::Slack,
        Provider::Discord,
        Provider::Mattermost,
        Provider::Matrix,
        Provider::WhatsApp,
        Provider::Web,
    ] {
        let mut message = incoming();
        message.provider = provider;
        let editable = provider != Provider::WhatsApp;
        let connector = Fake::new(editable);
        let mut turn = Turn::new(&connector, &message, ToolDisplay::default());
        let started = json!({
            "sessionUpdate":"tool_call", "toolCallId":"one", "kind":"execute",
            "status":"in_progress","title":"RAW_PRIVATE_TITLE @everyone",
            "rawInput":{"command":"RAW_PRIVATE_COMMAND"},
            "rawOutput":{"output":"RAW_PRIVATE_OUTPUT"},
            "content":[{"type":"content","content":{"type":"text","text":"RAW_PRIVATE_CONTENT"}}]
        });
        assert!(matches!(
            turn.handle_acp_tool_update(&started, AcpToolPreview::default())
                .await
                .unwrap(),
            Some(TurnDelivery::Activity)
        ));
        let delta = json!({
            "sessionUpdate":"tool_call_update", "toolCallId":"one",
            "title":"STILL_RAW_PRIVATE", "rawOutput":{"exitCode":77}
        });
        turn.handle_acp_tool_update(
            &delta,
            AcpToolPreview {
                command: Some("cargo test --locked"),
                input: Some("APPROVED_BUT_HIDDEN_INPUT"),
                output: Some("APPROVED_BUT_HIDDEN_OUTPUT"),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        if editable {
            let wire = connector.wire.lock().unwrap();
            assert_eq!(wire.len(), 2);
            assert!(wire[1].1.contains("💻 Terminal — running"));
        } else {
            assert_eq!(connector.writes("post"), 0);
        }
        let end = json!({
            "sessionUpdate":"tool_call_update","toolCallId":"one","status":"completed",
            "rawOutput":{"exitCode":77}
        });
        turn.handle_acp_tool_update(&end, AcpToolPreview::default())
            .await
            .unwrap();
        turn.handle(AgentEvent::Final("Done")).await.unwrap();
        let wire = connector.wire.lock().unwrap();
        assert_eq!(wire.iter().filter(|(kind, _)| *kind == "post").count(), 1);
        let final_notice = &wire[wire.len() - 2].1;
        assert!(
            final_notice.contains("💻 Terminal — completed"),
            "{provider:?}"
        );
        assert!(final_notice.contains("cargo test --locked"), "{provider:?}");
        if provider == Provider::Telegram
            || provider == Provider::Matrix
            || provider == Provider::Web
        {
            assert!(
                final_notice.contains("<code>") || final_notice.contains("<pre>"),
                "{provider:?}"
            );
        } else {
            assert!(final_notice.contains("```"), "{provider:?}");
        }
        for (_, rendered) in wire.iter() {
            assert!(
                !rendered.contains("RAW_PRIVATE") && !rendered.contains("APPROVED_BUT_HIDDEN"),
                "{provider:?}"
            );
        }
    }
}

#[cfg(feature = "acp")]
#[tokio::test]
async fn acp_ignores_unrouted_and_unknown_deltas_and_groups_only_explicit_ids() {
    use serde_json::json;
    let connector = Fake::new(true);
    let message = incoming();
    let mut turn = Turn::new(&connector, &message, ToolDisplay::default());
    for update in [
        json!({"sessionUpdate":"agent_message_chunk","content":"not a tool"}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"missing","status":"completed"}),
    ] {
        assert!(
            turn.handle_acp_tool_update(&update, AcpToolPreview::default())
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(connector.writes("post"), 0);
    let malformed = json!({"sessionUpdate":"tool_call","toolCallId":"a\nb","status":"failed"});
    assert!(matches!(
        turn.handle_acp_tool_update(&malformed, AcpToolPreview::default())
            .await,
        Err(Error::Payload)
    ));

    let add = |id| json!({"sessionUpdate":"tool_call","toolCallId":id,"kind":"read","status":"in_progress","title":"shell"});
    turn.handle_acp_tool_update(
        &add("read1"),
        AcpToolPreview {
            repeat_group: Some("mcp:fs:read"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    turn.handle_acp_tool_update(
        &add("read2"),
        AcpToolPreview {
            repeat_group: Some("mcp:fs:read"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let odd = json!({"sessionUpdate":"tool_call_update","toolCallId":"read2","kind":"unknownfuture","status":"unknownfuture"});
    turn.handle_acp_tool_update(&odd, AcpToolPreview::default())
        .await
        .unwrap();
    let wire = connector.wire.lock().unwrap();
    assert_eq!(wire.len(), 2);
    assert!(wire[1].1.contains("📖 Read — running (2x)"));
    assert!(!wire[1].1.contains("Terminal"));
}
