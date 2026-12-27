//! Host-owned approval controls for the web provider.
use super::{Role, WebChat};
use crate::{
    Error, Message,
    access::{AccessPolicy, Interaction},
};
use std::time::{Duration, Instant};

/// Selection supplied by the authenticated host, not by an agent message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WebApprovalChoice {
    Approve,
    Deny,
}

/// An in-memory approval scoped to one exact web instance, account and prompt.
/// Retain it on the server; never serialize this value into the browser.
/// Restarting the host invalidates this handle. The host owns any durable
/// action transaction and must not execute an action twice.
pub struct WebPendingApproval {
    origin: Message,
    prompt_id: u64,
    expires_at: Instant,
    consumed: bool,
}

impl WebPendingApproval {
    /// Render the controls beside this provider-issued row ID, not beside an
    /// arbitrary matching line of content.
    pub fn prompt_id(&self) -> u64 {
        self.prompt_id
    }
}

impl WebChat {
    /// Post the host's action-specific prompt in the original conversation or
    /// thread. A positive Approval rule is required, not a Command/Text rule.
    /// The host renders the two controls beside the returned prompt ID.
    pub fn post_approval_prompt(
        &self,
        to: &Message,
        text: &str,
        ttl: Duration,
        policy: &AccessPolicy<'_>,
    ) -> Result<WebPendingApproval, Error> {
        self.require_origin(to)?;
        if !policy.allows(to, Interaction::Approval) {
            return Err(Error::Authentication);
        }
        if ttl.is_zero() || ttl > Duration::from_secs(15 * 60) {
            return Err(Error::Configuration);
        }
        let expires_at = Instant::now() + ttl;
        let receipt = self.deliver(to, text, None, false, None)?;
        let mut origin = to.clone();
        origin.text.clear();
        Ok(WebPendingApproval {
            origin,
            prompt_id: receipt.message_id.parse().map_err(|_| Error::Payload)?,
            expires_at,
            consumed: false,
        })
    }

    /// Admit one click from the host-authenticated actor in this exact WebChat
    /// instance. Hosts must derive the actor from the session, never request
    /// fields, and serialize mutable access to one pending handle. Recheck
    /// current policy before calling. This method does not execute anything.
    pub fn admit_approval_click(
        &self,
        pending: &mut WebPendingApproval,
        authenticated_actor: &str,
        prompt_id: u64,
        choice: WebApprovalChoice,
        policy: &AccessPolicy<'_>,
    ) -> Result<WebApprovalChoice, Error> {
        self.require_origin(&pending.origin)?;
        if authenticated_actor != pending.origin.sender_id()
            || prompt_id != pending.prompt_id
            || !policy.allows(&pending.origin, Interaction::Approval)
        {
            return Err(Error::Authentication);
        }
        if pending.consumed || Instant::now() >= pending.expires_at {
            return Err(Error::TurnClosed);
        }
        if !self.state()?.transcript.iter().any(|row| {
            row.value.id == prompt_id
                && row.value.role == Role::Assistant
                && row.value.in_reply_to.as_deref() == Some(pending.origin.event_id())
        }) {
            return Err(Error::WrongDestination);
        }
        pending.consumed = true;
        Ok(choice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Provider,
        access::{AccessRule, ContextScope, SenderScope},
    };

    #[tokio::test]
    async fn approval_is_exact_user_prompt_thread_policy_and_one_time() {
        let (main, _main_inbox) = WebChat::new("room").unwrap();
        let (thread, mut inbox) = WebChat::for_thread("room", "thread").unwrap();
        let (replacement, _replacement_inbox) = WebChat::for_thread("room", "thread").unwrap();
        let origin = thread.submit("owner", "Try this").unwrap();
        let event = inbox.recv().await.unwrap();
        let rules = [AccessRule {
            provider: Provider::Web,
            conversation: "room",
            context: ContextScope::Thread("thread"),
            sender: SenderScope::Exact("owner"),
            interaction: Interaction::Approval,
        }];
        let policy = AccessPolicy::new(&rules);
        let revoked = AccessPolicy::new(&[]);
        let ttl = Duration::from_secs(30);
        assert!(matches!(
            thread.post_approval_prompt(&event, "Approve action?", ttl, &revoked),
            Err(Error::Authentication)
        ));
        let mut pending = thread
            .post_approval_prompt(&event, "Approve action?", ttl, &policy)
            .unwrap();
        let id = pending.prompt_id();
        let rows = thread.snapshot_after(0).unwrap().messages;
        assert_eq!(rows.last().unwrap().id, id);
        assert_eq!(
            rows.last().unwrap().in_reply_to.as_deref(),
            Some(origin.as_str())
        );
        assert!(main.snapshot_after(0).unwrap().messages.is_empty());
        assert_eq!(
            main.admit_approval_click(
                &mut pending,
                "owner",
                id,
                WebApprovalChoice::Approve,
                &policy
            ),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            replacement.admit_approval_click(
                &mut pending,
                "owner",
                id,
                WebApprovalChoice::Approve,
                &policy
            ),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            thread.admit_approval_click(
                &mut pending,
                "guest",
                id,
                WebApprovalChoice::Approve,
                &policy
            ),
            Err(Error::Authentication)
        );
        assert_eq!(
            thread.admit_approval_click(
                &mut pending,
                "owner",
                id + 1,
                WebApprovalChoice::Approve,
                &policy
            ),
            Err(Error::Authentication)
        );
        assert_eq!(
            thread.admit_approval_click(
                &mut pending,
                "owner",
                id,
                WebApprovalChoice::Approve,
                &revoked
            ),
            Err(Error::Authentication)
        );
        assert_eq!(
            thread.admit_approval_click(
                &mut pending,
                "owner",
                id,
                WebApprovalChoice::Deny,
                &policy
            ),
            Ok(WebApprovalChoice::Deny)
        );
        assert_eq!(
            thread.admit_approval_click(
                &mut pending,
                "owner",
                id,
                WebApprovalChoice::Approve,
                &policy
            ),
            Err(Error::TurnClosed)
        );

        let mut expired = thread
            .post_approval_prompt(&event, "Approve expired action?", ttl, &policy)
            .unwrap();
        let expired_id = expired.prompt_id();
        expired.expires_at = Instant::now();
        assert_eq!(
            thread.admit_approval_click(
                &mut expired,
                "owner",
                expired_id,
                WebApprovalChoice::Approve,
                &policy
            ),
            Err(Error::TurnClosed)
        );
    }
}
