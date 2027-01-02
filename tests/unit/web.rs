use super::*;
use crate::{Chat, format::ToolStatus};

#[tokio::test]
async fn isolates_conversations_and_limits_queued_input() {
    // Equal caller-facing conversation IDs do not grant access to a route.
    let (left, mut inbox) = WebChat::new("same").unwrap();
    let (right, _other_inbox) = WebChat::new("same").unwrap();
    for _ in 0..INBOX_LIMIT {
        left.submit("app-verified-user", "ping").unwrap();
    }
    assert_eq!(
        left.submit("app-verified-user", "extra"),
        Err(Error::GatewayBackpressure)
    );
    let snapshot = left.snapshot_after(0).unwrap();
    assert_eq!(snapshot.messages.len(), INBOX_LIMIT);
    let event = inbox.recv().await.unwrap();
    assert_eq!(event.provider(), Provider::Web);
    assert_eq!(event.sender_id(), "app-verified-user");
    assert_eq!(event.conversation_id(), "same");
    assert_eq!(
        right.respond(&event, "wrong session").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        right.indicate_typing(&event).await,
        Err(Error::WrongDestination)
    );
    assert!(right.snapshot_after(0).unwrap().messages.is_empty());
    left.submit("app-verified-user", "inbox drained one")
        .unwrap();
    assert!(
        left.snapshot_after(snapshot.cursor)
            .unwrap()
            .messages
            .iter()
            .all(|row| row.text != "extra")
    );
}

#[tokio::test]
async fn bounded_history_reports_omissions_and_stale_cursor() {
    let (web, mut inbox) = WebChat::new("room").unwrap();
    for _ in 0..(RETAINED + 2) {
        web.submit("fixture", "ping").unwrap();
        inbox.recv().await.unwrap();
    }
    let page = web.snapshot_after(0).unwrap();
    assert!(page.gap);
    assert_eq!(page.messages.len(), RETAINED);
    let reset = web.snapshot_after(u64::MAX).unwrap();
    assert!(reset.gap);
    assert_eq!(reset.cursor, page.cursor);
    assert_eq!(reset.messages[0].id, page.messages[0].id);
}

#[tokio::test]
async fn edits_replace_a_tool_row_without_crossing_session_bindings() {
    use crate::{AgentEvent, ToolDisplay, ToolUpdate, Turn};
    let (web, mut inbox) = WebChat::new("room").unwrap();
    let (other, mut other_inbox) = WebChat::new("room").unwrap();
    web.submit("fixture", "ping").unwrap();
    other.submit("fixture", "ping").unwrap();
    let event = inbox.recv().await.unwrap();
    let other_event = other_inbox.recv().await.unwrap();
    // Both transcripts produce the same public event IDs and message IDs.
    let receipt = web.respond(&event, "original").await.unwrap();
    other.respond(&other_event, "independent").await.unwrap();
    let posted = PostedReply::new(&event, receipt);
    let formatted = crate::format::render(Provider::Web, "replacement");
    assert_eq!(
        other
            .edit_formatted(&other_event, &posted, &formatted)
            .await,
        Err(Error::WrongDestination)
    );

    let mut turn = Turn::new(&web, &event, ToolDisplay::default());
    let mut running = ToolUpdate::new("call", "exec_command", ToolStatus::Running);
    running.command = Some("cargo test --locked");
    turn.handle(AgentEvent::Tool(running)).await.unwrap();
    let first = web.snapshot_after(2).unwrap();
    assert_eq!(first.messages.len(), 1);
    let row_id = first.messages[0].id;
    let mut completed = ToolUpdate::new("call", "exec_command", ToolStatus::Completed);
    completed.output = Some("PRIVATE_STDOUT");
    turn.handle(AgentEvent::Tool(completed)).await.unwrap();
    let changed = web.snapshot_after(first.cursor).unwrap();
    assert_eq!(changed.messages.len(), 1);
    assert_eq!(changed.messages[0].id, row_id);
    assert!(changed.messages[0].text.contains("cargo test --locked"));
    assert!(!changed.messages[0].text.contains("PRIVATE_STDOUT"));
    assert_ne!(changed.messages[0].text, first.messages[0].text);
    turn.handle(AgentEvent::Final("**Done**")).await.unwrap();
    let final_page = web.snapshot_after(changed.cursor).unwrap();
    assert_eq!(final_page.messages.len(), 1);
    assert!(final_page.messages[0].id > row_id);
    assert!(other.snapshot_after(2).unwrap().messages.is_empty());
    assert_eq!(web.snapshot_after(0).unwrap().messages.len(), 4);
}

#[tokio::test]
async fn agent_deltas_and_final_use_one_browser_reply() {
    use crate::{AgentEvent, ToolDisplay, Turn, TurnDelivery};
    let (web, mut inbox) = WebChat::new("streaming").unwrap();
    web.submit("owner", "hello").unwrap();
    let input = inbox.recv().await.unwrap();
    let mut turn = Turn::new(&web, &input, ToolDisplay::default());

    turn.handle(AgentEvent::TextDelta("**First**"))
        .await
        .unwrap();
    let first = web.snapshot_after(1).unwrap();
    assert_eq!(first.messages.len(), 1);
    let id = first.messages[0].id;
    assert_eq!(
        first.messages[0].formatted_html.as_deref(),
        Some("<b>First</b>")
    );

    turn.handle(AgentEvent::TextDelta(" second")).await.unwrap();
    let updated = web.snapshot_after(first.cursor).unwrap();
    assert_eq!(updated.messages.len(), 1);
    assert_eq!(updated.messages[0].id, id);
    assert_eq!(updated.messages[0].text, "First second");

    let result = turn.handle(AgentEvent::Final("**Done**")).await.unwrap();
    let TurnDelivery::Finished {
        reply: Some(receipt),
        activity_error: None,
    } = result
    else {
        panic!("expected final receipt");
    };
    assert_eq!(receipt.message_id, id.to_string());
    let full = web.snapshot_after(0).unwrap();
    assert_eq!(full.messages.len(), 2);
    assert_eq!(full.messages[1].id, id);
    assert_eq!(
        full.messages[1].formatted_html.as_deref(),
        Some("<b>Done</b>")
    );
}

#[tokio::test]
async fn attachment_captions_use_utf16_limits_even_when_blank() {
    let (chat, mut inbox) = WebChat::new("room").unwrap();
    let file = Attachment::new("sample.txt", vec![1]).unwrap();
    let input = "\u{3000}".repeat(INPUT_LIMIT);
    let output = "\u{3000}".repeat(OUTPUT_LIMIT);
    assert_eq!(chat.submit("owner", &input), Err(Error::TextLimit));
    assert_eq!(
        chat.submit_with_attachment("owner", &format!("{input} "), file.clone()),
        Err(Error::TextLimit)
    );
    chat.submit_with_attachment("owner", &input, file.clone())
        .unwrap();
    let event = inbox.recv().await.unwrap();
    assert_eq!(event.text(), input);
    assert!(matches!(
        chat.reply_with_attachment(&event, &format!("{output} "), &file)
            .await,
        Err(Error::TextLimit)
    ));
    chat.reply_with_attachment(&event, &output, &file)
        .await
        .unwrap();
    assert_eq!(chat.snapshot_after(0).unwrap().messages[1].text, output);
}

#[tokio::test]
async fn attachment_round_trip_and_early_eviction_are_bound_to_the_web_instance() {
    let (chat, mut inbox) = WebChat::new("room").unwrap();
    let (other, _inbox) = WebChat::new("room").unwrap();
    let sent = Attachment::new("build report.bin", vec![0, 127, 128, 255]).unwrap();
    let id = chat
        .submit_with_attachment("fixture", "", sent.clone())
        .unwrap();
    let event = inbox.recv().await.unwrap();
    assert!(event.text().is_empty());
    assert_eq!(event.attachment().unwrap().filename, "build report.bin");
    assert_eq!(
        chat.receive_attachment(&event)
            .await
            .unwrap()
            .unwrap()
            .bytes(),
        sent.bytes()
    );
    assert!(matches!(
        other.receive_attachment(&event).await,
        Err(Error::WrongDestination)
    ));
    assert_eq!(
        other.reply_with_attachment(&event, "", &sent).await,
        Err(Error::WrongDestination)
    );
    let reply = chat.reply_with_attachment(&event, "", &sent).await.unwrap();
    let id = id.parse().unwrap();
    let reply_id = reply.message_id.parse().unwrap();
    assert!(other.retained_attachment(id).unwrap().is_none());
    let snapshot = chat.snapshot_after(0).unwrap();
    assert_eq!(snapshot.messages.len(), 2);
    assert_eq!(snapshot.messages[1].attachment.as_ref().unwrap().size, 4);
    assert_eq!(
        chat.retained_attachment(reply_id).unwrap().unwrap().bytes(),
        sent.bytes()
    );
    let large = Attachment::new("full.bin", vec![42; crate::MAX_ATTACHMENT_BYTES]).unwrap();
    for _ in 0..(RETAINED_ATTACHMENT_BYTES / crate::MAX_ATTACHMENT_BYTES) {
        chat.reply_with_attachment(&event, "", &large)
            .await
            .unwrap();
    }
    let page = chat.snapshot_after(snapshot.cursor).unwrap();
    assert!(page.gap);
    assert_eq!(
        page.messages.len(),
        RETAINED_ATTACHMENT_BYTES / crate::MAX_ATTACHMENT_BYTES
    );
    assert!(chat.retained_attachment(id).unwrap().is_none());
    assert!(chat.retained_attachment(reply_id).unwrap().is_none());
}

#[tokio::test]
async fn host_selected_threads_preserve_metadata_without_sharing_routes() {
    let (main, mut main_inbox) = WebChat::new("room").unwrap();
    let (thread, mut thread_inbox) = WebChat::for_thread("room", "thread").unwrap();
    let (sibling, mut sibling_inbox) = WebChat::for_thread("room", "sibling").unwrap();
    let (duplicate, _duplicate_inbox) = WebChat::for_thread("room", "thread").unwrap();

    main.submit("fixture", "main message").unwrap();
    thread.submit("fixture", "thread message").unwrap();
    sibling.submit("fixture", "sibling message").unwrap();
    let main_event = main_inbox.recv().await.unwrap();
    let thread_event = thread_inbox.recv().await.unwrap();
    let sibling_event = sibling_inbox.recv().await.unwrap();
    assert_eq!(thread_event.conversation_id(), "room");
    assert_eq!(main_event.thread_id(), None);
    assert_eq!(thread_event.thread_id(), Some("thread"));
    assert_eq!(sibling_event.thread_id(), Some("sibling"));
    assert_eq!(main_event.event_id(), thread_event.event_id());
    for other in [&main, &sibling, &duplicate] {
        assert_eq!(
            other
                .respond(&thread_event, "not the selected thread")
                .await,
            Err(Error::WrongDestination)
        );
    }
    thread
        .respond(&thread_event, "thread response")
        .await
        .unwrap();
    assert_eq!(thread.snapshot_after(0).unwrap().messages.len(), 2);
    assert_eq!(main.snapshot_after(0).unwrap().messages.len(), 1);
    assert_eq!(sibling.snapshot_after(0).unwrap().messages.len(), 1);
    assert!(duplicate.snapshot_after(0).unwrap().messages.is_empty());
    assert!(matches!(
        WebChat::for_thread("room", ""),
        Err(Error::Configuration)
    ));
}

#[tokio::test]
async fn typing_is_scoped_to_the_original_turn_and_route() {
    let (web, mut inbox) = WebChat::new("same").unwrap();
    let (other, _other_inbox) = WebChat::new("same").unwrap();
    web.submit("fixture", "first").unwrap();
    web.submit("fixture", "second").unwrap();
    let first = inbox.recv().await.unwrap();
    let second = inbox.recv().await.unwrap();
    let cursor = web.snapshot_after(0).unwrap().cursor;
    assert_eq!(web.typing(&first).await, Ok(TypingOutcome::Sent));
    assert_eq!(web.typing(&second).await, Ok(TypingOutcome::Sent));
    assert_eq!(other.stop_typing(&first), Err(Error::WrongDestination));
    assert!(!other.snapshot_after(0).unwrap().typing);
    assert!(web.snapshot_after(cursor).unwrap().typing);
    assert!(web.reply(&first, "").await.is_err());
    web.stop_typing(&second).unwrap();
    assert!(web.snapshot_after(cursor).unwrap().typing);
    web.typing(&second).await.unwrap();
    web.reply(&first, "first completed").await.unwrap();
    assert!(web.snapshot_after(cursor).unwrap().typing);
    web.stop_typing(&second).unwrap();
    web.stop_typing(&second).unwrap();
    assert!(!web.snapshot_after(cursor).unwrap().typing);
}

#[tokio::test]
async fn retained_event_typing_expires_refreshes_and_cannot_reappear_after_eviction() {
    let (web, mut inbox) = WebChat::new("room").unwrap();
    web.submit("fixture", "turn").unwrap();
    let event = inbox.recv().await.unwrap();
    let started = Instant::now();
    web.typing(&event).await.unwrap();
    let now = Instant::now();
    {
        let mut state = web.state().unwrap();
        let expiry = state.typing_for(event.event_id()).unwrap();
        let active_until = expiry.unwrap();
        assert!(active_until >= started + Duration::from_secs(5));
        assert!(active_until <= now + Duration::from_secs(5));
        *expiry = Some(now);
    }
    assert!(!web.snapshot_after(0).unwrap().typing);
    web.typing(&event).await.unwrap();
    assert!(web.snapshot_after(0).unwrap().typing);
    for _ in 0..RETAINED {
        web.submit("fixture", "later turn").unwrap();
        inbox.recv().await.unwrap();
    }
    assert!(!web.snapshot_after(0).unwrap().typing);
    assert_eq!(web.typing(&event).await, Ok(TypingOutcome::Unsupported));
    web.stop_typing(&event).unwrap();
    assert!(!web.snapshot_after(0).unwrap().typing);
}
