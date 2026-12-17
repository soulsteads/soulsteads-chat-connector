//! Shared host-policy assertions applied to ordinary provider-native text fixtures.
use crate::{
    Message, Provider,
    access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
    commands::{CommandCatalog, CommandSpec},
};

pub(crate) const TEXT: &str = "/reasoning high";

pub(crate) fn assert_command(
    message: &Message,
    provider: Provider,
    conversation: &str,
    context: ContextScope<'_>,
    sender: &str,
) {
    let specs = [CommandSpec {
        name: "reasoning",
        description: "Choose reasoning effort",
    }];
    let catalog = CommandCatalog::new(&specs).unwrap();
    let rule = AccessRule {
        provider,
        conversation,
        context,
        sender: SenderScope::Exact(sender),
        interaction: Interaction::Command,
    };
    let admitted = catalog
        .admit_text(message, &AccessPolicy::new(&[rule]), None)
        .expect("ordinary text matching the exact command grant");
    assert_eq!(admitted.command.name, "reasoning");
    assert_eq!(admitted.arguments, "high");

    let denied_context = match context {
        ContextScope::Main => ContextScope::Thread("another-thread"),
        _ => ContextScope::Main,
    };
    for rule in [
        AccessRule {
            conversation: "another-room",
            ..rule
        },
        AccessRule {
            sender: SenderScope::Exact("another-user"),
            ..rule
        },
        AccessRule {
            context: denied_context,
            ..rule
        },
        AccessRule {
            interaction: Interaction::Text,
            ..rule
        },
    ] {
        assert!(
            catalog
                .admit_text(message, &AccessPolicy::new(&[rule]), None)
                .is_none()
        );
    }
}
