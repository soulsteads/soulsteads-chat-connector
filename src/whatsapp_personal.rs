//! Experimental personal WhatsApp linked-device connector (not the Cloud API).
use crate::{Destination, Error, Message, Provider, Receipt, Reply, check_text};
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;
use whatsapp_rust::{
    Client, Jid,
    bot::{BotHandle, MessageContext},
    prelude::{Bot, MessageBuilderExt, SqliteStore},
    waproto::whatsapp as wa,
};

const MAX_TEXT: usize = 4096;
const EVENT_CAPACITY: usize = 64;
const STORE_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

/// A private linked-device event. A pairing QR payload is credential material;
/// display it to the account owner only, and don't print it to logs.
#[non_exhaustive]
pub enum Event {
    PairingQr {
        payload: String,
        expires_in: Duration,
    },
    Connected,
    Message(Message),
}

/// Render a private pairing payload for the owner's terminal. Treat the
/// rendered QR exactly like the original payload; never log or share it.
pub fn render_pairing_qr(payload: &str) -> Result<String, Error> {
    let code = qrcode::QrCode::new(payload.as_bytes()).map_err(|_| Error::Payload)?;
    Ok(code
        .render::<qrcode::render::unicode::Dense1x2>()
        .quiet_zone(true)
        .build())
}

#[derive(Clone)]
pub(super) struct Route {
    session: Arc<()>,
    chat: Jid,
    quote: Box<wa::ContextInfo>,
}

impl fmt::Debug for Route {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PersonalWhatsAppRoute(<private>)")
    }
}

struct SessionFiles {
    db: PathBuf,
    // A dedicated lock, separate from SQLite's transaction locks.
    exclusive: Arc<File>,
}

impl SessionFiles {
    fn open(directory: &Path) -> Result<Self, Error> {
        let metadata = fs::symlink_metadata(directory).map_err(|_| Error::Configuration)?;
        if !directory.is_absolute()
            || !metadata.is_dir()
            || metadata.permissions().mode() & 0o777 != 0o700
            || directory.canonicalize().map_err(|_| Error::Configuration)? != directory
        {
            return Err(Error::Configuration);
        }
        let open_private = |name: &str| -> Result<File, Error> {
            let path = directory.join(name);
            let file = match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let info = fs::symlink_metadata(&path).map_err(|_| Error::Configuration)?;
                    if !info.is_file()
                        || info.nlink() != 1
                        || info.uid() != metadata.uid()
                        || info.permissions().mode() & 0o777 != 0o600
                    {
                        return Err(Error::Configuration);
                    }
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&path)
                        .map_err(|_| Error::Configuration)?
                }
                Err(_) => return Err(Error::Configuration),
            };
            let info = file.metadata().map_err(|_| Error::Configuration)?;
            if info.nlink() != 1 || info.uid() != metadata.uid() {
                return Err(Error::Configuration);
            }
            Ok(file)
        };
        let exclusive = open_private("link.lock")?;
        exclusive.try_lock().map_err(|_| Error::Configuration)?;
        open_private("device.sqlite")?;
        // Only the app owner can access this directory. Do not import other
        // apps' databases or accept SQLite sidecar symlinks.
        for suffix in ["-journal", "-wal", "-shm"] {
            let path = directory.join(format!("device.sqlite{suffix}"));
            match fs::symlink_metadata(path) {
                Ok(info) if info.is_file() && info.nlink() == 1 && info.uid() == metadata.uid() => {
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(Error::Configuration),
            }
        }
        Ok(Self {
            db: directory.join("device.sqlite"),
            exclusive: Arc::new(exclusive),
        })
    }
}

#[derive(Clone)]
struct Events {
    tx: mpsc::Sender<Event>,
    overflow: Arc<AtomicBool>,
}

impl Events {
    fn push(&self, event: Event) {
        if matches!(
            self.tx.try_send(event),
            Err(mpsc::error::TrySendError::Full(_))
        ) {
            self.overflow.store(true, Ordering::Release);
        }
    }
}

/// A single personal linked device. Keep its database private; it contains
/// long-lived WhatsApp credentials. Not a supported Meta integration.
#[must_use = "call close() after using the linked-device session"]
pub struct PersonalWhatsApp {
    // Drop the running handle before releasing the app lock.
    runner: Option<BotHandle>,
    client: Arc<Client>,
    session: Arc<()>,
    inbox: mpsc::Receiver<Event>,
    overflow: Arc<AtomicBool>,
    _files: SessionFiles,
    store_guard: tokio::task::JoinHandle<()>,
}

impl PersonalWhatsApp {
    /// Start an owner-authorized device link (or use its prior session). Supply
    /// an existing canonical mode-0700 directory for this connector alone.
    /// Only the exact configured contact JID is exposed to the application.
    /// The QR code, if needed, is delivered through `next_event`.
    pub async fn connect(session_directory: &Path, allowed_contact: &str) -> Result<Self, Error> {
        let allowed = canonical_contact(allowed_contact)?;
        let files = SessionFiles::open(session_directory)?;
        let db_path = files.db.to_str().ok_or(Error::Configuration)?;
        let store = SqliteStore::open(db_path)
            .await
            .map_err(|_| Error::Configuration)?;
        let session = Arc::new(());
        let (tx, inbox) = mpsc::channel(EVENT_CAPACITY);
        let overflow = Arc::new(AtomicBool::new(false));
        let events = Events {
            tx,
            overflow: overflow.clone(),
        };
        let message_events = events.clone();
        let qr_events = events.clone();
        let binding = session.clone();
        let bot = Bot::builder()
            .with_backend(store)
            .skip_history_sync()
            .on_qr_code(move |payload, expires_in| {
                qr_events.push(Event::PairingQr {
                    payload,
                    expires_in,
                });
                std::future::ready(())
            })
            .on_connected(move |_| {
                events.push(Event::Connected);
                std::future::ready(())
            })
            .on_message(move |ctx| {
                if let Some(event) = incoming(&binding, &allowed, ctx) {
                    message_events.push(Event::Message(event));
                }
                std::future::ready(())
            })
            .build()
            .await
            .map_err(|_| Error::Configuration)?;
        let client = bot.client();
        // The upstream driver's Drop requests cancellation without joining it.
        // Keep this installation locked until its actual store owner has ended,
        // even if the caller drops us or cancels the shutdown future.
        let released = client.store_release();
        let exclusive = files.exclusive.clone();
        let store_guard = tokio::spawn(async move {
            released.wait().await;
            drop(exclusive);
        });
        Ok(Self {
            runner: Some(bot.spawn()),
            client,
            session,
            inbox,
            overflow,
            _files: files,
            store_guard,
        })
    }

    /// Wait for the next event. A slow consumer must stop and reconcile when
    /// this reports backpressure: missed events are not automatically replayed.
    pub async fn next_event(&mut self) -> Result<Event, Error> {
        if self.overflow.load(Ordering::Acquire) {
            return Err(Error::GatewayBackpressure);
        }
        let runner = self.runner.as_mut().ok_or(Error::Transport)?;
        tokio::select! {
            event = self.inbox.recv() => {
                if self.overflow.load(Ordering::Acquire) {
                    return Err(Error::GatewayBackpressure);
                }
                event.ok_or(Error::Transport)
            },
            _ = runner => {
                self.runner.take();
                Err(Error::Transport)
            }
        }
    }

    /// Set a chat-state indicator in this message's original direct chat.
    /// This does not mark the incoming message as read.
    pub async fn set_typing(&self, to: &Message, active: bool) -> Result<(), Error> {
        let route = reply_route(&self.session, to)?;
        if self.overflow.load(Ordering::Acquire) {
            return Err(Error::GatewayBackpressure);
        }
        if active {
            self.client.chatstate().send_composing(&route.chat).await
        } else {
            self.client.chatstate().send_paused(&route.chat).await
        }
        .map_err(|_| Error::Transport)
    }

    /// Gracefully stop the transport and wait briefly for its store to close.
    /// A store-release timeout returns a transport error; the background store
    /// owner retains the session lock until the SDK actually releases it.
    pub async fn close(self) -> Result<(), Error> {
        let Self {
            runner,
            client,
            _files: files,
            store_guard,
            ..
        } = self;
        let clean = if let Some(runner) = runner {
            runner.shutdown().await.is_clean()
        } else {
            client.shutdown().await.is_clean()
        };
        drop(client);
        // Dropping the join handle on timeout detaches the guard; it must not
        // abort the task and release the lock while the SDK still owns the store.
        tokio::time::timeout(STORE_RELEASE_TIMEOUT, store_guard)
            .await
            .map_err(|_| Error::Transport)?
            .map_err(|_| Error::Transport)?;
        drop(files);
        if !clean {
            return Err(Error::Transport);
        }
        Ok(())
    }
}

fn canonical_contact(raw: &str) -> Result<Jid, Error> {
    let jid: Jid = raw.parse().map_err(|_| Error::Configuration)?;
    if !(jid.is_pn() || jid.is_lid())
        || jid.user_base().is_empty()
        || !jid.user_base().bytes().all(|b| b.is_ascii_digit())
        || jid.to_non_ad() != jid
        || jid.to_string() != raw
    {
        return Err(Error::Configuration);
    }
    Ok(jid)
}

fn admit(
    allowed: &Jid,
    chat: &Jid,
    sender: &Jid,
    is_group: bool,
    is_from_me: bool,
    offline: bool,
    text: &str,
) -> bool {
    !is_group
        && !is_from_me
        && !offline
        && &chat.to_non_ad() == allowed
        && &sender.to_non_ad() == allowed
        && check_text(text, MAX_TEXT).is_ok()
}

fn incoming(session: &Arc<()>, allowed: &Jid, ctx: MessageContext) -> Option<Message> {
    let source = &ctx.info.source;
    if ctx.info.is_status_stanza
        || ctx.info.unavailable_request_id.is_some()
        || ctx.info.bot_info.is_some()
        || !ctx.info.edit.to_string_val().is_empty()
        || ctx.ephemeral_expiration.is_some_and(|seconds| seconds != 0)
        || !ctx.message.protocol_message.is_unset()
    {
        return None;
    }
    // Only top-level, ordinary text. Never unwrap history, edited, view-once,
    // ephemeral, group, reaction, or media messages.
    let text = ctx.message.conversation.as_deref().or_else(|| {
        ctx.message
            .extended_text_message
            .as_option()?
            .text
            .as_deref()
    })?;
    if !admit(
        allowed,
        &source.chat,
        &source.sender,
        source.is_group,
        source.is_from_me,
        ctx.info.is_offline,
        text,
    ) {
        return None;
    }
    let event_id = ctx.info.id.to_string();
    if event_id.is_empty()
        || event_id.len() > 256
        || !event_id.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return None;
    }
    let mut quote = ctx.build_quote_context();
    // Retain only the admitted text, not other protobuf fields from the event.
    quote.quoted_message =
        whatsapp_rust::waproto::protobuf::MessageField::some(wa::Message::text(text));
    Some(Message {
        provider: Provider::WhatsAppPersonal,
        event_id,
        sender_id: allowed.to_string(),
        conversation_id: source.chat.to_string(),
        thread_id: None,
        text: text.into(),
        destination: Box::new(Destination::WhatsAppPersonal(Route {
            session: session.clone(),
            chat: source.chat.clone(),
            quote: Box::new(quote),
        })),
    })
}

fn reply_route<'a>(session: &Arc<()>, event: &'a Message) -> Result<&'a Route, Error> {
    match event.destination.as_ref() {
        Destination::WhatsAppPersonal(route) if Arc::ptr_eq(session, &route.session) => Ok(route),
        _ => Err(Error::WrongDestination),
    }
}

fn reply_packet(
    session: &Arc<()>,
    event: &Message,
    text: &str,
) -> Result<(Jid, wa::Message), Error> {
    let route = reply_route(session, event)?;
    check_text(text, MAX_TEXT)?;
    let packet = wa::Message::text_with_context(text, route.quote.as_ref().clone());
    Ok((route.chat.clone(), packet))
}

impl Reply for PersonalWhatsApp {
    async fn reply(&self, to: &Message, text: &str) -> Result<Receipt, Error> {
        let (chat, packet) = reply_packet(&self.session, to, text)?;
        if self.overflow.load(Ordering::Acquire) {
            return Err(Error::GatewayBackpressure);
        }
        let sent = self
            .client
            .send(whatsapp_rust::SendRequest::new(&chat, packet))
            .await
            .map_err(|_| Error::Transport)?;
        Ok(Receipt {
            message_id: sent.message_id.to_string(),
        })
    }
    async fn reply_formatted(
        &self,
        to: &Message,
        text: &crate::format::FormattedText,
    ) -> Result<Receipt, Error> {
        if text.provider() != Provider::WhatsAppPersonal {
            return Err(Error::WrongDestination);
        }
        self.reply(to, text.body()).await
    }
}

impl crate::Typing for PersonalWhatsApp {
    async fn typing(&self, to: &Message) -> Result<crate::TypingOutcome, Error> {
        self.set_typing(to, true).await?;
        Ok(crate::TypingOutcome::Sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_configured_dm_only() {
        let allowed = canonical_contact("12345@s.whatsapp.net").unwrap();
        let another = canonical_contact("54321@s.whatsapp.net").unwrap();
        let group: Jid = "123@g.us".parse().unwrap();
        let status: Jid = "status@broadcast".parse().unwrap();
        assert!(admit(
            &allowed, &allowed, &allowed, false, false, false, "ping"
        ));
        for (chat, sender, is_group, is_from_me, offline, text) in [
            (&group, &allowed, true, false, false, "ping"),
            (&status, &allowed, false, false, false, "ping"),
            (&another, &another, false, false, false, "ping"),
            (&allowed, &another, false, false, false, "ping"),
            (&allowed, &allowed, false, true, false, "ping"),
            (&allowed, &allowed, false, false, true, "ping"),
            (&allowed, &allowed, false, false, false, " "),
        ] {
            assert!(!admit(
                &allowed, chat, sender, is_group, is_from_me, offline, text
            ));
        }
        assert!(canonical_contact("123@g.us").is_err());
        assert!(canonical_contact("12345:1@s.whatsapp.net").is_err());
    }

    #[test]
    fn quote_is_bound_to_the_exact_connector() {
        let session = Arc::new(());
        let chat = canonical_contact("12345@s.whatsapp.net").unwrap();
        let mut quote = wa::ContextInfo::default();
        quote.stanza_id = Some("stanza-123".into());
        quote.participant = Some(chat.to_string());
        let incoming = Message {
            provider: Provider::WhatsAppPersonal,
            event_id: "stanza-123".into(),
            sender_id: chat.to_string(),
            conversation_id: chat.to_string(),
            thread_id: None,
            text: "ping".into(),
            destination: Box::new(Destination::WhatsAppPersonal(Route {
                session: session.clone(),
                chat: chat.clone(),
                quote: Box::new(quote),
            })),
        };
        let (recipient, reply) = reply_packet(&session, &incoming, "pong").unwrap();
        assert_eq!(recipient, chat);
        let text = reply.extended_text_message.as_option().unwrap();
        assert_eq!(text.text.as_deref(), Some("pong"));
        assert_eq!(
            text.context_info.as_option().unwrap().stanza_id.as_deref(),
            Some("stanza-123")
        );
        assert_eq!(
            reply_packet(&Arc::new(()), &incoming, "blocked").unwrap_err(),
            Error::WrongDestination
        );
        assert_eq!(
            reply_packet(&session, &incoming, " ").unwrap_err(),
            Error::TextLimit
        );
    }

    #[test]
    fn private_store_and_exclusive_lock() {
        use std::os::unix::fs::{DirBuilderExt, symlink};
        let directory = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "soulsteads-wa-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let files = SessionFiles::open(&directory).unwrap();
        assert!(SessionFiles::open(&directory).is_err());
        assert_eq!(
            fs::symlink_metadata(&files.db)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        drop(files);
        assert!(SessionFiles::open(&directory).is_ok());
        fs::remove_file(directory.join("device.sqlite")).unwrap();
        symlink(directory.join("link.lock"), directory.join("device.sqlite")).unwrap();
        assert!(SessionFiles::open(&directory).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn close_is_bounded_without_unlocking_a_store_still_owned_by_the_worker() {
        use std::os::unix::fs::DirBuilderExt;
        let directory = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "soulsteads-wa-close-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let files = SessionFiles::open(&directory).unwrap();
        let store = SqliteStore::open(files.db.to_str().unwrap()).await.unwrap();
        // A real SDK client with no started transport or account link.
        let bot = Bot::builder().with_backend(store).build().await.unwrap();
        let client = bot.client();
        drop(bot);
        let exclusive = files.exclusive.clone();
        let (release, wait) = tokio::sync::oneshot::channel();
        let (released, done) = tokio::sync::oneshot::channel();
        let store_guard = tokio::spawn(async move {
            let _ = wait.await;
            drop(exclusive);
            let _ = released.send(());
        });
        let connector = PersonalWhatsApp {
            runner: None,
            client,
            session: Arc::new(()),
            inbox: mpsc::channel(1).1,
            overflow: Arc::new(AtomicBool::new(false)),
            _files: files,
            store_guard,
        };

        let result = tokio::time::timeout(Duration::from_secs(5), connector.close()).await;
        let blocked_while_owned = SessionFiles::open(&directory).is_err();
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), done)
            .await
            .unwrap()
            .unwrap();
        let reopened = SessionFiles::open(&directory).is_ok();
        fs::remove_dir_all(&directory).unwrap();

        assert_eq!(
            result.expect("close must settle before the caller deadline"),
            Err(Error::Transport)
        );
        assert!(blocked_while_owned);
        assert!(reopened);
    }

    #[test]
    fn shared_bounded_queue_reports_overflow() {
        let (tx, _rx) = mpsc::channel(1);
        let events = Events {
            tx,
            overflow: Arc::new(AtomicBool::new(false)),
        };
        events.push(Event::Connected);
        assert!(!events.overflow.load(Ordering::Acquire));
        events.push(Event::Connected);
        assert!(events.overflow.load(Ordering::Acquire));
    }
}
