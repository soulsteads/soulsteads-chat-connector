//! Authenticated Slack Web API reply destinations. The host owns persistence.
use super::{Slack, decode_tag, id, valid_timestamp};
use crate::{Error, Message, Receipt};
use hmac::{Hmac, Mac};
use sha2::Sha256;

const VERSION: &str = "slack-reply-v1";
// Three 64-byte IDs, a 32-byte timestamp, version, mode, delimiters and tag.
const MAX_TARGET_BYTES: usize = 320;

fn signer(key: &[u8; 32], payload: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("fixed-length HMAC key");
    mac.update(payload.as_bytes());
    mac
}

impl Slack {
    /// Save the route of [`crate::Reply::reply`]: reply under the thread root,
    /// starting a thread for a top-level message. Only seal authorized events.
    /// Use a separate random 32-byte key per installation, outside the queue.
    /// This authenticates routing IDs but does not encrypt them or prevent replay.
    pub fn seal_reply(&self, to: &Message, key: &[u8; 32]) -> Result<String, Error> {
        self.seal_route(to, key, "thread")
    }

    /// Like [`Self::seal_reply`], but preserve the surface of the inbound
    /// message: main stays in main and a thread stays under its original root.
    /// The worker cannot override this decision when sending.
    pub fn seal_reply_in_context(&self, to: &Message, key: &[u8; 32]) -> Result<String, Error> {
        let mode = if to.context() == crate::ChatContext::Main {
            "main"
        } else {
            "thread"
        };
        self.seal_route(to, key, mode)
    }

    fn seal_route(&self, to: &Message, key: &[u8; 32], mode: &str) -> Result<String, Error> {
        let (channel, root) = self.reply_destination(to)?;
        let payload = format!(
            "{VERSION}:{}:{}:{channel}:{root}:{mode}",
            self.workspace, self.app
        );
        let tag = signer(key, &payload).finalize().into_bytes();
        Ok(format!("{payload}.{tag:x}"))
    }

    /// Send plain text to a saved Slack route with the original installation's
    /// key. No automatic retry or fallback. Reconcile uncertain attempts first.
    pub async fn reply_to_sealed(
        &self,
        sealed: &str,
        key: &[u8; 32],
        text: &str,
    ) -> Result<Receipt, Error> {
        let (channel, thread) = self.open_route(sealed, key)?;
        self.post_reply(channel, thread, text, false).await
    }

    /// Render agent Markdown and send it to the exact signed route. As with
    /// [`Self::reply_to_sealed`], the caller owns expiry and replay control.
    pub async fn respond_to_sealed(
        &self,
        sealed: &str,
        key: &[u8; 32],
        agent_text: &str,
    ) -> Result<Receipt, Error> {
        let (channel, thread) = self.open_route(sealed, key)?;
        let rendered = crate::format::render(crate::Provider::Slack, agent_text);
        self.post_reply(channel, thread, rendered.body(), true)
            .await
    }

    fn open_route<'a>(
        &self,
        sealed: &'a str,
        key: &[u8; 32],
    ) -> Result<(&'a str, Option<&'a str>), Error> {
        if sealed.len() > MAX_TARGET_BYTES {
            return Err(Error::Authentication);
        }
        let (payload, tag) = sealed.rsplit_once('.').ok_or(Error::Authentication)?;
        signer(key, payload)
            .verify_slice(&decode_tag(tag).ok_or(Error::Authentication)?)
            .map_err(|_| Error::Authentication)?;
        let mut fields = payload.split(':');
        let [
            Some(VERSION),
            Some(team),
            Some(app),
            Some(channel),
            Some(root),
            Some(mode),
            None,
        ] = std::array::from_fn(|_| fields.next())
        else {
            return Err(Error::Payload);
        };
        if team != self.workspace || app != self.app {
            return Err(Error::WrongDestination);
        }
        if !id(channel) || !valid_timestamp(root) {
            return Err(Error::Payload);
        }
        match mode {
            "thread" => Ok((channel, Some(root))),
            "main" => Ok((channel, None)),
            _ => Err(Error::Payload),
        }
    }
}
