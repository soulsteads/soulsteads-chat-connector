use super::{MatrixClient, MatrixRoom, RoomEventSubscription};
use crate::Error;
use matrix_sdk::{
    Room, RoomState,
    ruma::{
        EventId, OwnedEventId, OwnedUserId,
        events::{
            reaction::{OriginalSyncReactionEvent, ReactionEventContent},
            relation::Annotation,
        },
    },
};
use std::{
    collections::{HashSet, VecDeque},
    future::Future,
    sync::{Arc, Mutex},
};

const MAX_REACTION_KEY_BYTES: usize = 64;
const RECENT_REACTIONS: usize = 4_096;

/// An original annotation observed in the room's SDK sync timeline.
#[derive(Clone, Debug)]
pub struct RoomReaction {
    pub event_id: OwnedEventId,
    pub target: OwnedEventId,
    pub sender: OwnedUserId,
    pub key: String,
}

pub type RoomReactionSubscription = RoomEventSubscription;

impl MatrixClient {
    /// Observe reaction additions by other users in joined rooms. Register
    /// after the initial sync so historical timeline events are skipped.
    /// Dropping the subscription removes it. The host must authorize the
    /// room, sender, and target before acting on a reaction.
    pub fn on_room_reaction<F, Fut>(&self, handler: F) -> RoomReactionSubscription
    where
        F: Fn(MatrixRoom, RoomReaction) -> Fut + Send + Sync + Clone + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let recent = Arc::new(Mutex::new(ReactionHistory::default()));
        let handle =
            self.0
                .add_event_handler(move |event: OriginalSyncReactionEvent, room: Room| {
                    let handler = handler.clone();
                    let recent = recent.clone();
                    async move {
                        let annotation = event.content.relates_to;
                        if room.state() != RoomState::Joined
                            || room.client().user_id() == Some(event.sender.as_ref())
                            || !valid_event_id(&event.event_id)
                            || !valid_event_id(&annotation.event_id)
                            || !valid_key(&annotation.key)
                            || !recent
                                .lock()
                                .expect("reaction history")
                                .insert(&event.event_id)
                        {
                            return;
                        }
                        handler(
                            MatrixRoom(room),
                            RoomReaction {
                                event_id: event.event_id,
                                target: annotation.event_id,
                                sender: event.sender,
                                key: annotation.key,
                            },
                        )
                        .await;
                    }
                });
        RoomReactionSubscription {
            client: self.0.clone(),
            handle: Some(handle),
        }
    }
}

impl MatrixRoom {
    /// Send an annotation using the SDK and return its event ID. Matrix
    /// exposes reaction keys to the homeserver even in encrypted rooms.
    pub async fn send_reaction(
        &self,
        target: &OwnedEventId,
        key: &str,
    ) -> Result<OwnedEventId, Error> {
        if !valid_event_id(target) || !valid_key(key) {
            return Err(Error::Payload);
        }
        self.ensure_supported_room().await?;
        let content = ReactionEventContent::new(Annotation::new(target.clone(), key.to_owned()));
        Ok(self
            .0
            .send(content)
            .await
            .map_err(|_| Error::Transport)?
            .response
            .event_id)
    }
}

fn valid_event_id(id: &EventId) -> bool {
    (2..=255).contains(&id.as_str().len())
        && !id.as_str().chars().any(char::is_whitespace)
        && !id.as_str().chars().any(char::is_control)
}

fn valid_key(key: &str) -> bool {
    key.len() <= MAX_REACTION_KEY_BYTES
        && !key.trim().is_empty()
        && !key.chars().any(char::is_control)
}

#[derive(Default)]
struct ReactionHistory {
    ids: HashSet<OwnedEventId>,
    order: VecDeque<OwnedEventId>,
}

impl ReactionHistory {
    fn insert(&mut self, event_id: &EventId) -> bool {
        if !self.ids.insert(event_id.to_owned()) {
            return false;
        }
        self.order.push_back(event_id.to_owned());
        if self.order.len() > RECENT_REACTIONS {
            let oldest = self.order.pop_front().expect("recent reaction");
            self.ids.remove(&oldest);
        }
        true
    }
}
