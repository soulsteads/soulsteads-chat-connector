//! Optional, default-deny admission rules for one configured connector.
//!
//! Apply these rules after connector authentication and before invoking an
//! agent. Rules do not authenticate a sender, prove ownership, or validate a
//! command or approval payload.
use crate::{ChatContext, Message, Provider};

/// The operation the host is considering, not a claim from a message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Interaction {
    Text,
    Attachment,
    Command,
    Approval,
}

/// Which part of an exact conversation this rule permits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextScope<'a> {
    Main,
    Thread(&'a str),
    /// Explicitly include the main chat and every thread in it.
    MainAndThreads,
}

/// The sender must still come from the authenticated connector event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SenderScope<'a> {
    Exact(&'a str),
    /// Permits text and attachment interactions only. Commands and approvals
    /// never match this scope.
    AnyInConversation,
}

/// One positive grant. Conversation and sender identifiers use the provider's
/// normalized opaque identifiers, not display names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccessRule<'a> {
    pub provider: Provider,
    pub conversation: &'a str,
    pub context: ContextScope<'a>,
    pub sender: SenderScope<'a>,
    pub interaction: Interaction,
}

/// A list of positive grants scoped to one connector installation. Empty
/// lists deny everything; omitted interactions are never permitted.
#[derive(Clone, Copy, Debug, Default)]
pub struct AccessPolicy<'a> {
    rules: &'a [AccessRule<'a>],
}

impl<'a> AccessPolicy<'a> {
    pub const fn new(rules: &'a [AccessRule<'a>]) -> Self {
        Self { rules }
    }

    pub fn allows(&self, message: &Message, interaction: Interaction) -> bool {
        self.matches(
            message.provider(),
            message.conversation_id(),
            message.context(),
            message.sender_id(),
            interaction,
        )
    }

    pub(crate) fn matches(
        &self,
        provider: Provider,
        conversation: &str,
        context: ChatContext<'_>,
        sender: &str,
        interaction: Interaction,
    ) -> bool {
        if conversation.is_empty()
            || sender.is_empty()
            || matches!(context, ChatContext::Unknown)
            || matches!(context, ChatContext::Thread(id) if id.is_empty())
        {
            return false;
        }
        self.rules.iter().any(|rule| {
            rule.provider == provider
                && rule.conversation == conversation
                && rule.interaction == interaction
                && match (rule.context, &context) {
                    (ContextScope::MainAndThreads, ChatContext::Main | ChatContext::Thread(_))
                    | (ContextScope::Main, ChatContext::Main) => true,
                    (ContextScope::Thread(expected), ChatContext::Thread(actual)) => {
                        expected == *actual
                    }
                    _ => false,
                }
                && match rule.sender {
                    SenderScope::Exact(expected) => expected == sender,
                    SenderScope::AnyInConversation => {
                        matches!(interaction, Interaction::Text | Interaction::Attachment)
                    }
                }
        })
    }
}

#[cfg(test)]
mod tests {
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
}
