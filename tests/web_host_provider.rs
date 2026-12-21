//! Exercise the packaged API from a host with its own room/thread selection.
//! No router, web service, UI, or model is supplied by the crate here.

use soulsteads_chat_connector::{
    Attachment, AttachmentChat, Chat, ChatContext, Error, Message, Provider,
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    web::WebChat,
};

async fn handle(
    provider: &dyn AttachmentChat,
    policy: &AccessPolicy<'_>,
    incoming: &Message,
) -> Result<(), Error> {
    let interaction = if incoming.attachment().is_some() {
        Interaction::Attachment
    } else {
        Interaction::Text
    };
    if !policy.allows(incoming, interaction) {
        return Ok(());
    }
    if let Some(artifact) = provider.receive_attachment(incoming).await? {
        provider
            .reply_with_attachment_in_context(incoming, "Received", &artifact)
            .await?;
    } else {
        provider
            .respond_in_context(incoming, "**Received**")
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn host_owns_admission_and_provider_preserves_the_selected_chat() {
    let rule = AccessRule {
        provider: Provider::Web,
        conversation: "room",
        context: ContextScope::Main,
        sender: SenderScope::Exact("owner"),
        interaction: Interaction::Text,
    };
    let rules = [
        rule,
        AccessRule {
            context: ContextScope::Thread("job"),
            interaction: Interaction::Attachment,
            ..rule
        },
    ];
    let policy = AccessPolicy::new(&rules);
    let (main, mut main_inbox) = WebChat::new("room").unwrap();
    let (thread, mut thread_inbox) = WebChat::for_thread("room", "job").unwrap();
    let (different, _) = WebChat::for_thread("room", "job").unwrap();
    let file = Attachment::new("result.txt", b"fixture bytes".to_vec()).unwrap();

    main.submit("owner", "hello").unwrap();
    let message = main_inbox.recv().await.unwrap();
    assert_eq!(message.context(), ChatContext::Main);
    handle(&main, &policy, &message).await.unwrap();
    assert_eq!(main.snapshot_after(0).unwrap().messages.len(), 2);

    thread
        .submit_with_attachment("guest", "", file.clone())
        .unwrap();
    let message = thread_inbox.recv().await.unwrap();
    assert_eq!(message.context(), ChatContext::Thread("job"));
    handle(&thread, &policy, &message).await.unwrap();
    assert_eq!(thread.snapshot_after(0).unwrap().messages.len(), 1);

    thread.submit_with_attachment("owner", "", file).unwrap();
    let message = thread_inbox.recv().await.unwrap();
    assert!(matches!(
        different.receive_attachment(&message).await,
        Err(Error::WrongDestination)
    ));
    handle(&thread, &policy, &message).await.unwrap();
    let attachment_id = thread
        .snapshot_after(0)
        .unwrap()
        .messages
        .last()
        .unwrap()
        .id;
    assert_eq!(
        thread
            .retained_attachment(attachment_id)
            .unwrap()
            .unwrap()
            .bytes(),
        b"fixture bytes"
    );
    assert!(main.retained_attachment(attachment_id).unwrap().is_none());
    assert!(different.snapshot_after(0).unwrap().messages.is_empty());
}

#[tokio::test]
async fn host_command_picker_and_dispatch_share_the_registered_names_and_permissions() {
    use soulsteads_chat_connector::commands::{CommandCatalog, CommandSpec};

    let commands = [CommandSpec {
        name: "reasoning",
        description: "Choose a reasoning effort",
    }];
    let catalog = CommandCatalog::new(&commands).unwrap();
    assert_eq!(catalog.entries()[0].name, "reasoning");
    let rules = [AccessRule {
        provider: Provider::Web,
        conversation: "room",
        context: ContextScope::Thread("job"),
        sender: SenderScope::Exact("owner"),
        interaction: Interaction::Command,
    }];
    let policy = AccessPolicy::new(&rules);
    let (room, mut main) = WebChat::new("room").unwrap();
    let (thread, mut inbox) = WebChat::for_thread("room", "job").unwrap();
    room.submit("owner", "/reasoning high").unwrap();
    thread.submit("guest", "/reasoning high").unwrap();
    thread.submit("owner", "/unregistered high").unwrap();
    thread.submit("owner", "> /reasoning high").unwrap();
    thread.submit("owner", "/reasoning@different high").unwrap();
    thread
        .submit_with_attachment(
            "owner",
            "/reasoning high",
            Attachment::new("notes.txt", b"fixture".to_vec()).unwrap(),
        )
        .unwrap();
    thread.submit("owner", "/reasoning high").unwrap();
    let mut executed = Vec::new();
    for inbound in [
        main.recv().await.unwrap(),
        inbox.recv().await.unwrap(),
        inbox.recv().await.unwrap(),
        inbox.recv().await.unwrap(),
        inbox.recv().await.unwrap(),
        inbox.recv().await.unwrap(),
        inbox.recv().await.unwrap(),
    ] {
        if let Some(call) = catalog.admit_text(&inbound, &policy, None) {
            assert_eq!(inbound.context(), ChatContext::Thread("job"));
            let display = format!("Reasoning set to {}", call.arguments);
            thread.respond_quoted(&inbound, &display).await.unwrap();
            executed.push((call.command.name, call.arguments.to_owned()));
        }
    }
    assert_eq!(executed, [("reasoning", "high".to_owned())]);
    let room = room.snapshot_after(0).unwrap();
    assert_eq!(room.messages.len(), 1);
    let thread = thread.snapshot_after(0).unwrap();
    let reply = thread.messages.last().unwrap();
    assert_eq!(reply.text, "Reasoning set to high");
    assert!(reply.quote_source);
    assert_eq!(
        reply.in_reply_to.as_deref(),
        Some(
            thread.messages[thread.messages.len() - 2]
                .id
                .to_string()
                .as_str()
        )
    );
}
