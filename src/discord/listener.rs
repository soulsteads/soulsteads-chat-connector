//! Application-facing listener with bounded Discord session recovery.
use super::{Discord, Error, Gateway, Message, Recovery, ResumeStatus, ResumeTicket, Scope};
use std::time::Duration;
use tokio::time::{Instant, sleep_until};

const MAX_RESUME_ATTEMPTS: u32 = 4;
const FIRST_RETRY: Duration = Duration::from_millis(250);

/// A normalized incoming message or a discontinuity in the stream.
#[derive(Debug)]
pub enum ListenerEvent {
    Message(Message),
    /// Some inbound events may be missing. The listener will not silently
    /// start a new session; call [Listener::start_new_session] to continue.
    Gap {
        reason: GapReason,
        error: Error,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapReason {
    /// No valid session was available for Discord to resume.
    SessionUnavailable,
    /// The bounded reconnect budget ran out before Discord confirmed resume.
    ResumeAttemptsExhausted,
}

#[derive(Debug, thiserror::Error)]
pub enum ListenerError {
    #[error(transparent)]
    Gateway(#[from] Error),
    #[error("Discord delivery gap: start a new session explicitly to continue")]
    GapRequiresNewSession,
    #[error("a fresh Discord session can only be started after a delivery gap")]
    NotInGap,
    #[error("the Discord listener has stopped")]
    Stopped,
}

enum State {
    Reading(Gateway),
    TryingResume { ticket: ResumeTicket, error: Error },
    Gap,
    Stopped,
}

/// Managed input for one bot installation. Use the connector's normal
/// [crate::Reply] interface to send replies. Recovery never retries a send.
pub struct Listener<'a> {
    discord: &'a Discord,
    scope: Scope,
    state: State,
    resume_attempts: u32,
    retry_at: Option<Instant>,
    #[cfg(test)]
    fixture: Option<&'a str>,
}

impl Discord {
    /// Listen for Discord messages with automatic, bounded session resume.
    /// The initial connection may fail. See [Listener::next_event] for the
    /// recovery behavior once the connection is established.
    pub async fn listen(&self, scope: Scope) -> Result<Listener<'_>, ListenerError> {
        Ok(Listener::new(self, scope, self.connect(scope).await?))
    }
}

impl<'a> Listener<'a> {
    fn new(discord: &'a Discord, scope: Scope, gateway: Gateway) -> Self {
        Self {
            discord,
            scope,
            state: State::Reading(gateway),
            resume_attempts: 0,
            retry_at: None,
            #[cfg(test)]
            fixture: None,
        }
    }

    /// Get the next message or delivery gap. The listener will try up to four
    /// resumes with 250 ms, 500 ms, 1 s and 2 s of backoff, resetting that
    /// budget only after Discord confirms a resume.
    ///
    /// Canceling this wait preserves already-queued messages. An interrupted
    /// connection attempt counts against the budget.
    pub async fn next_event(&mut self) -> Result<ListenerEvent, ListenerError> {
        loop {
            match &mut self.state {
                State::Reading(gateway) => {
                    let result = gateway.next_message().await;
                    if gateway.resume_status() == ResumeStatus::Resumed {
                        self.resume_attempts = 0;
                        self.retry_at = None;
                    }
                    match result {
                        Ok(message) => return Ok(ListenerEvent::Message(message)),
                        Err(error) => match gateway.take_recovery() {
                            Some(Recovery::Resume(ticket)) => {
                                self.state = State::TryingResume { ticket, error };
                            }
                            Some(Recovery::Gap) => {
                                return Ok(self.gap(GapReason::SessionUnavailable, error));
                            }
                            Some(Recovery::Stop) | None => {
                                self.state = State::Stopped;
                                return Err(error.into());
                            }
                        },
                    }
                }
                State::TryingResume { ticket, error } => {
                    if self.resume_attempts >= MAX_RESUME_ATTEMPTS {
                        // Move out the last error without cloning provider data.
                        let State::TryingResume { error, .. } =
                            std::mem::replace(&mut self.state, State::Gap)
                        else {
                            unreachable!("matched resume state");
                        };
                        return Ok(ListenerEvent::Gap {
                            reason: GapReason::ResumeAttemptsExhausted,
                            error,
                        });
                    }
                    #[cfg(test)]
                    let interval = if self.fixture.is_some() {
                        Duration::from_millis(10)
                    } else {
                        FIRST_RETRY
                    };
                    #[cfg(not(test))]
                    let interval = FIRST_RETRY;
                    let delay = interval * (1 << self.resume_attempts);
                    let deadline = *self.retry_at.get_or_insert_with(|| Instant::now() + delay);
                    sleep_until(deadline).await;
                    self.retry_at = None;
                    self.resume_attempts += 1;
                    #[cfg(test)]
                    let result = self.discord.resume_to(ticket, self.fixture).await;
                    #[cfg(not(test))]
                    let result = self.discord.resume(ticket).await;
                    match result {
                        Ok(connection) => self.state = State::Reading(connection),
                        Err(reconnect_error) => match reconnect_error {
                            Error::Configuration
                            | Error::WrongDestination
                            | Error::Authentication
                            | Error::Payload
                            | Error::GatewayClosed(Some(4004 | 4010..=4014)) => {
                                self.state = State::Stopped;
                                return Err(reconnect_error.into());
                            }
                            Error::GatewayClosed(Some(1000 | 1001 | 4003 | 4007 | 4009)) => {
                                return Ok(self.gap(GapReason::SessionUnavailable, reconnect_error));
                            }
                            _ => *error = reconnect_error,
                        },
                    }
                }
                State::Gap => return Err(ListenerError::GapRequiresNewSession),
                State::Stopped => return Err(ListenerError::Stopped),
            }
        }
    }

    fn gap(&mut self, reason: GapReason, error: Error) -> ListenerEvent {
        self.state = State::Gap;
        self.retry_at = None;
        ListenerEvent::Gap { reason, error }
    }

    /// Explicitly start a fresh session after observing a delivery gap. This
    /// does not recover missed events or retry a reply.
    pub async fn start_new_session(&mut self) -> Result<(), ListenerError> {
        if !matches!(self.state, State::Gap) {
            return Err(ListenerError::NotInGap);
        }
        #[cfg(test)]
        let connection = if let Some(endpoint) = self.fixture {
            self.discord.connect_to(endpoint, self.scope).await?
        } else {
            self.discord.connect(self.scope).await?
        };
        #[cfg(not(test))]
        let connection = self.discord.connect(self.scope).await?;
        self.state = State::Reading(connection);
        self.resume_attempts = 0;
        self.retry_at = None;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/discord/listener.rs"]
mod tests;
