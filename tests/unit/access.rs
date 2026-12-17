use super::*;

fn rule(
    context: ContextScope<'static>,
    sender: SenderScope<'static>,
    interaction: Interaction,
) -> AccessRule<'static> {
    AccessRule {
        provider: Provider::Slack,
        conversation: "room",
        context,
        sender,
        interaction,
    }
}

#[test]
fn matches_only_the_exact_provider_room_context_sender_and_interaction() {
    let rules = [
        rule(
            ContextScope::Main,
            SenderScope::AnyInConversation,
            Interaction::Text,
        ),
        rule(
            ContextScope::Thread("123"),
            SenderScope::Exact("owner"),
            Interaction::Command,
        ),
    ];
    let policy = AccessPolicy::new(&rules);
    let test = |p, r, c, s, i| policy.matches(p, r, c, s, i);
    use {
        ChatContext::{Main, Thread},
        Interaction::{Attachment, Command, Text},
        Provider::{Discord, Slack},
    };
    assert!(test(Slack, "room", Main, "guest", Text));
    assert!(test(Slack, "room", Thread("123"), "owner", Command));
    assert!(!test(Discord, "room", Main, "guest", Text));
    assert!(!test(Slack, "other", Main, "guest", Text));
    assert!(!test(Slack, "room", Thread("123"), "guest", Text));
    assert!(!test(Slack, "room", Thread("124"), "owner", Command));
    assert!(!test(Slack, "room", Thread("123"), "guest", Command));
    assert!(!test(Slack, "room", Main, "owner", Command));
    assert!(!test(Slack, "room", Main, "guest", Attachment));
}

#[test]
fn privileged_grants_require_exact_sender_and_all_threads_are_opt_in() {
    let rules = [
        rule(
            ContextScope::MainAndThreads,
            SenderScope::AnyInConversation,
            Interaction::Approval,
        ),
        rule(
            ContextScope::MainAndThreads,
            SenderScope::AnyInConversation,
            Interaction::Command,
        ),
        rule(
            ContextScope::MainAndThreads,
            SenderScope::AnyInConversation,
            Interaction::Attachment,
        ),
    ];
    let policy = AccessPolicy::new(&rules);
    use {
        ChatContext::{Main, Thread},
        Interaction::{Approval, Attachment, Command},
        Provider::Slack,
    };
    assert!(policy.matches(Slack, "room", Main, "guest", Attachment));
    assert!(policy.matches(Slack, "room", Thread("123"), "guest", Attachment));
    assert!(!policy.matches(Slack, "room", Main, "guest", Approval));
    assert!(!policy.matches(Slack, "room", Thread("123"), "guest", Command));
    assert!(!policy.matches(Slack, "room", Thread(""), "guest", Attachment));
    assert!(!policy.matches(Slack, "room", ChatContext::Unknown, "guest", Attachment));
    assert!(!policy.matches(Slack, "room", Main, "", Attachment));
    assert!(!AccessPolicy::default().matches(Slack, "room", Main, "guest", Attachment));
}
