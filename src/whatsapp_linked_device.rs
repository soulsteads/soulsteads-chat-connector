//! Opt-in native WhatsApp linked-device lifecycle foundation.
//!
//! This is separate from the signed Business Cloud API. It does not admit
//! senders, dispatch agent work, or expose messages or receipts yet. The host
//! explicitly chooses a private, exclusively used authentication directory,
//! displays QR material privately, and starts the session.

use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, watch};
use whatsapp_rust::{bot::Bot, transport::TransportFactory};
use whatsapp_rust_sqlite_storage::SqliteStore;

/// A local observation of the running SDK, not evidence of message delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Health {
    AwaitingConnection,
    Connected,
    Stopped,
}

/// Secret pairing material. Do not log, publish, or send this object to chat.
/// It intentionally has no Debug, Display, Clone, or serialization implementation.
pub struct PairingQr {
    svg: String,
    valid_for: Duration,
}

impl PairingQr {
    /// Rendered private QR image, usable only for explicit device linking.
    pub fn svg(&self) -> &str {
        &self.svg
    }

    /// Provider-reported validity from the time the QR was issued.
    pub fn valid_for(&self) -> Duration {
        self.valid_for
    }
}

fn render_qr(code: &str, valid_for: Duration) -> Option<PairingQr> {
    let svg = qrcode::QrCode::new(code.as_bytes())
        .ok()?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(320, 320)
        .build();
    Some(PairingQr { svg, valid_for })
}

/// Redacted failures: never include a filesystem path, QR, or credential.
#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum Error {
    #[error("linked-device state requires a private, exclusively used host directory")]
    InvalidState,
    #[error("linked-device storage could not be opened")]
    Storage,
    #[error("linked-device SDK could not be prepared")]
    Preparation,
}

/// Opaque, prepared SDK state. No network starts until explicitly run.
pub struct LinkedDevice {
    bot: Bot,
    pairing: Arc<PairingGate>,
}

// Pairing callbacks cannot outlive the explicit host run. On stop, cancel
// an in-flight callback future and drain its delivery lock before reporting
// Stopped. A host callback is responsible for any tasks it independently
// launches.
struct PairingGate {
    enabled: watch::Sender<bool>,
    delivery: Mutex<()>,
}

impl PairingGate {
    fn new() -> Arc<Self> {
        let (enabled, _) = watch::channel(false);
        Arc::new(Self {
            enabled,
            delivery: Mutex::new(()),
        })
    }

    async fn deliver<F, Fut>(&self, code: String, valid_for: Duration, pairing: Arc<F>)
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let _delivery = self.delivery.lock().await;
        let mut enabled = self.enabled.subscribe();
        if !*enabled.borrow() {
            return;
        }
        let Some(qr) = render_qr(&code, valid_for) else {
            return;
        };
        tokio::select! {
            biased;
            _ = enabled.wait_for(|enabled| !*enabled) => {},
            _ = async move { pairing(qr).await } => {},
        }
    }
}

struct ActivePairing(Arc<PairingGate>);

impl ActivePairing {
    fn new(gate: Arc<PairingGate>) -> Self {
        gate.enabled.send_replace(true);
        Self(gate)
    }

    fn disable(&self) {
        self.0.enabled.send_replace(false);
    }

    async fn stop(&self) {
        self.disable();
        let _delivery = self.0.delivery.lock().await;
    }
}

impl Drop for ActivePairing {
    fn drop(&mut self) {
        self.disable();
    }
}

impl LinkedDevice {
    /// Prepare one local state database in an existing host-approved directory.
    /// All physical ancestors must be owned by root or the current UID and
    /// protected from unrelated writers; root-owned sticky temporary
    /// ancestors are accepted. No account is enrolled by this constructor.
    /// The callback receives secret QR material only if the host subsequently
    /// starts the session. The caller must keep the directory exclusively
    /// assigned to one instance, and must trust root and same-UID processes.
    #[cfg(unix)]
    pub async fn prepare<F, Fut>(directory: &Path, pairing: F) -> Result<Self, Error>
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self::prepare_inner(
            directory,
            pairing,
            whatsapp_rust::transport::TokioWebSocketTransportFactory::new(),
            None,
        )
        .await
    }

    #[cfg(unix)]
    async fn prepare_inner<F, Fut, T>(
        directory: &Path,
        pairing: F,
        transport: T,
        version: Option<(u32, u32, u32)>,
    ) -> Result<Self, Error>
    where
        F: Fn(PairingQr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
        T: TransportFactory + 'static,
    {
        let database = private_database(directory)?;
        let database = database.to_str().ok_or(Error::InvalidState)?;
        let store = SqliteStore::new(database)
            .await
            .map_err(|_| Error::Storage)?;
        let mut builder = Bot::builder()
            .with_backend(store)
            .with_transport_factory(transport);
        if let Some(version) = version {
            builder = builder.with_version(version);
        }
        let pairing = Arc::new(pairing);
        let gate = PairingGate::new();
        let callback_gate = gate.clone();
        let bot = builder
            .on_qr_code(move |code, valid_for| {
                let gate = callback_gate.clone();
                let pairing = pairing.clone();
                async move { gate.deliver(code, valid_for, pairing).await }
            })
            .build()
            .await
            .map_err(|_| Error::Preparation)?;
        Ok(Self { bot, pairing: gate })
    }

    /// Explicitly connect the approved linked device. Stop on true or when
    /// the host drops its shutdown sender, flushing the native SDK first.
    /// An initial stop never starts the SDK. This foundation has no message
    /// callback and must not be used as a production messaging adapter yet.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>, mut observe: impl FnMut(Health)) {
        if *shutdown.borrow() || shutdown.has_changed().is_err() {
            observe(Health::Stopped);
            return;
        }
        observe(Health::AwaitingConnection);
        let active_pairing = ActivePairing::new(self.pairing);
        let client = self.bot.client();
        // Drive the SDK on this task rather than waiting on a detached
        // handshake after the host has requested disconnect.
        {
            let running = self.bot.run();
            tokio::pin!(running);
            let mut ticks = tokio::time::interval(Duration::from_secs(1));
            let mut last = Health::AwaitingConnection;
            loop {
                tokio::select! {
                    biased;
                    result = shutdown.changed() => {
                        if result.is_err() || *shutdown.borrow() {
                            active_pairing.disable();
                            client.disconnect().await;
                            break;
                        }
                    }
                    () = &mut running => break,
                    _ = ticks.tick() => {
                        let state = if client.is_connected() && client.is_logged_in() {
                            Health::Connected
                        } else {
                            Health::AwaitingConnection
                        };
                        if state != last {
                            observe(state);
                            last = state;
                        }
                    }
                }
            }
        }
        // The local run future is dropped before reporting Stopped.
        active_pairing.stop().await;
        observe(Health::Stopped);
    }
}

// The SDK opens SQLite by pathname rather than an already opened directory
// descriptor. Every ancestor must therefore be controlled by the operator
// or root and resist replacement by unrelated accounts. A root-owned sticky
// temporary directory (such as /tmp) is the exception: sticky-bit entry
// ownership prevents another unprivileged account replacing the next
// checked, trusted entry. This is not isolation from root or the same UID.
#[cfg(unix)]
fn trusted_ancestor(uid: u32, mode: u32, owner: u32) -> bool {
    (uid == 0 || uid == owner) && (mode & 0o022 == 0 || (uid == 0 && mode & 0o1000 != 0))
}

#[cfg(unix)]
fn private_database(directory: &Path) -> Result<PathBuf, Error> {
    use std::{
        fs::{self, OpenOptions},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::Component,
    };

    if directory.as_os_str().is_empty() {
        return Err(Error::InvalidState);
    }
    let directory = if directory.is_absolute() {
        directory.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| Error::InvalidState)?
            .join(directory)
    };
    let owner = rustix::process::geteuid().as_raw();
    let mut current = PathBuf::new();
    for part in directory.components() {
        if part == Component::ParentDir {
            return Err(Error::InvalidState);
        }
        current.push(part.as_os_str());
        let metadata = fs::symlink_metadata(&current).map_err(|_| Error::InvalidState)?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || !trusted_ancestor(metadata.uid(), metadata.mode(), owner)
        {
            return Err(Error::InvalidState);
        }
    }
    let metadata = fs::symlink_metadata(&directory).map_err(|_| Error::InvalidState)?;
    if metadata.uid() != owner || metadata.mode() & 0o777 != 0o700 {
        return Err(Error::InvalidState);
    }
    // SQLite's path semantics admit URI options. Only a normal filesystem
    // path should reach the SDK, with no query or fragment interpretation.
    if directory
        .to_str()
        .is_none_or(|path| path.contains(['?', '#', '\0']))
    {
        return Err(Error::InvalidState);
    }

    let check_files = || -> Result<(), Error> {
        for name in [
            "whatsapp.db",
            "whatsapp.db-wal",
            "whatsapp.db-shm",
            "whatsapp.db-journal",
            "pairing-qr.svg",
        ] {
            match fs::symlink_metadata(directory.join(name)) {
                Ok(metadata)
                    if metadata.is_file()
                        && metadata.uid() == owner
                        && metadata.nlink() == 1
                        && metadata.mode() & 0o077 == 0 => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(Error::InvalidState),
            }
        }
        Ok(())
    };
    check_files()?;
    let database = directory.join("whatsapp.db");
    match OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&database)
    {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(Error::Storage),
    }
    check_files()?;
    Ok(database)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    fn directory() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().canonicalize().unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        (root, directory)
    }

    #[test]
    fn pairing_qr_is_rendered_without_literal_payload() {
        let qr = render_qr("offline-synthetic-pairing", Duration::from_secs(30)).unwrap();
        assert!(qr.svg().contains("<svg"));
        assert!(!qr.svg().contains("offline-synthetic-pairing"));
        assert_eq!(qr.valid_for(), Duration::from_secs(30));
    }

    #[tokio::test]
    async fn pairing_callback_only_runs_while_host_session_is_active() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let gate = PairingGate::new();
        let attempts = Arc::new(AtomicUsize::new(0));
        let ended = Arc::new(AtomicUsize::new(0));
        struct Ended(Arc<AtomicUsize>);
        impl Drop for Ended {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let started = Arc::new(tokio::sync::Notify::new());
        let callback = Arc::new({
            let attempts = attempts.clone();
            let ended = ended.clone();
            let started = started.clone();
            move |_qr| {
                let attempts = attempts.clone();
                let ended = ended.clone();
                let started = started.clone();
                async move {
                    let _ended = Ended(ended);
                    attempts.fetch_add(1, Ordering::SeqCst);
                    started.notify_one();
                    std::future::pending::<()>().await;
                }
            }
        });
        gate.deliver(
            "fixture-before-run".into(),
            Duration::from_secs(30),
            callback.clone(),
        )
        .await;
        assert_eq!(attempts.load(Ordering::SeqCst), 0);
        let active = ActivePairing::new(gate.clone());
        let pending = tokio::spawn({
            let gate = gate.clone();
            let callback = callback.clone();
            async move {
                gate.deliver("fixture-active".into(), Duration::from_secs(30), callback)
                    .await
            }
        });
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), active.stop())
            .await
            .unwrap();
        pending.await.unwrap();
        assert_eq!(ended.load(Ordering::SeqCst), 1);
        gate.deliver(
            "fixture-after-stop".into(),
            Duration::from_secs(30),
            callback,
        )
        .await;
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn storage_rejects_missing_shared_and_linked_paths() {
        let (_root, directory) = directory();
        assert_eq!(
            private_database(Path::new("")).unwrap_err(),
            Error::InvalidState
        );
        assert_eq!(
            private_database(&directory.join("absent")).unwrap_err(),
            Error::InvalidState
        );
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            private_database(&directory).unwrap_err(),
            Error::InvalidState
        );
        assert!(!directory.join("whatsapp.db").exists());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let alias = directory.join("alias");
        symlink(&directory, &alias).unwrap();
        assert_eq!(private_database(&alias).unwrap_err(), Error::InvalidState);
        let sentinel = directory.join("sentinel");
        fs::write(&sentinel, b"untouched").unwrap();
        fs::set_permissions(&sentinel, fs::Permissions::from_mode(0o600)).unwrap();
        let journal = directory.join("whatsapp.db-wal");
        symlink(&sentinel, &journal).unwrap();
        assert_eq!(
            private_database(&directory).unwrap_err(),
            Error::InvalidState
        );
        fs::remove_file(&journal).unwrap();
        fs::hard_link(&sentinel, &journal).unwrap();
        assert_eq!(
            private_database(&directory).unwrap_err(),
            Error::InvalidState
        );
        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        assert!(!directory.join("whatsapp.db").exists());
    }

    #[test]
    fn ancestor_policy_accepts_only_trusted_owners_and_safe_modes() {
        // Synthetic UID/mode cases: no chown, sudo or foreign directory access.
        let owner = 12001;
        assert!(trusted_ancestor(0, 0o755, owner));
        assert!(trusted_ancestor(owner, 0o700, owner));
        assert!(trusted_ancestor(0, 0o1777, owner));
        assert!(!trusted_ancestor(0, 0o777, owner));
        assert!(!trusted_ancestor(owner, 0o770, owner));
        assert!(!trusted_ancestor(owner, 0o1777, owner));
        assert!(!trusted_ancestor(owner + 1, 0o755, owner));
        assert!(!trusted_ancestor(owner + 1, 0o1777, owner));
    }

    #[tokio::test]
    async fn storage_refuses_replaceable_ancestor_before_sdk_preparation() {
        let (_root, directory) = directory();
        let parent = directory.join("owner-controlled-fixture-parent");
        fs::create_dir(&parent).unwrap();
        let auth = parent.join("private-auth");
        fs::create_dir(&auth).unwrap();
        fs::set_permissions(&auth, fs::Permissions::from_mode(0o700)).unwrap();
        let sentinel = auth.join("fixture-sentinel");
        fs::write(&sentinel, b"unchanged").unwrap();

        for unsafe_mode in [0o777, 0o770] {
            fs::set_permissions(&parent, fs::Permissions::from_mode(unsafe_mode)).unwrap();
            let denied = LinkedDevice::prepare(&auth, |_| async {
                panic!("untrusted parent must not admit QR callback")
            })
            .await;
            assert!(matches!(denied, Err(Error::InvalidState)));
            assert!(!auth.join("whatsapp.db").exists());
            assert_eq!(fs::read(&sentinel).unwrap(), b"unchanged");
        }
        if rustix::process::geteuid().as_raw() != 0 {
            // Sticky protection is not an exception for an ordinary user's
            // writable ancestor, because that owner is not a trusted root.
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o1777)).unwrap();
            assert!(matches!(
                LinkedDevice::prepare(&auth, |_| async {
                    panic!("user-owned sticky parent must not admit pairing")
                })
                .await,
                Err(Error::InvalidState)
            ));
            assert!(!auth.join("whatsapp.db").exists());
        }

        // Positive control: the exact same private directory becomes
        // admissible once its physical ancestor is owner-only.
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        let device =
            LinkedDevice::prepare(&auth, |_| async { panic!("preparation must not pair") })
                .await
                .unwrap();
        drop(device);
        assert!(fs::metadata(auth.join("whatsapp.db")).unwrap().len() > 0);
        assert_eq!(fs::read(&sentinel).unwrap(), b"unchanged");
    }

    #[tokio::test]
    async fn prepare_reopens_native_sqlite_without_network_or_qr_callback() {
        let (_root, directory) = directory();
        for _ in 0..2 {
            let device = LinkedDevice::prepare(&directory, |_| async {
                panic!("preparation never issues a pairing QR")
            })
            .await
            .unwrap();
            drop(device);
            let db = directory.join("whatsapp.db");
            assert!(fs::metadata(&db).unwrap().len() > 0);
            assert_eq!(fs::metadata(&db).unwrap().permissions().mode() & 0o077, 0);
        }
    }

    #[tokio::test]
    async fn synthetic_sdk_loopback_first_noise_packet_then_stop() {
        let (_root, directory) = directory();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (send, received) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let frame = socket.next().await.unwrap().unwrap();
            assert!(frame.is_binary() && frame.into_data().len() > 32);
            send.send(()).unwrap();
            while socket.next().await.is_some() {}
        });
        // The transport override is private and used only by this fixture.
        // An explicit fixed version avoids SDK version discovery.
        let transport = whatsapp_rust::transport::TokioWebSocketTransportFactory::new()
            .with_url(format!("ws://{address}/ws"));
        let device = LinkedDevice::prepare_inner(
            &directory,
            |_| async { panic!("fixture never pairs a real device") },
            transport,
            Some((2, 3000, 0)),
        )
        .await
        .unwrap();
        let (stop, receiver) = watch::channel(false);
        let health = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = health.clone();
        let task =
            tokio::spawn(device.run(receiver, move |state| observed.lock().unwrap().push(state)));
        tokio::time::timeout(Duration::from_secs(10), received)
            .await
            .unwrap()
            .unwrap();
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(15), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            *health.lock().unwrap(),
            [Health::AwaitingConnection, Health::Stopped]
        );
        // The incomplete server handshake is still held by the fixture;
        // shutdown must close it rather than leave a detached connection.
        tokio::time::timeout(Duration::from_secs(5), peer)
            .await
            .expect("SDK socket was still open after shutdown")
            .unwrap();
        // A stopped session must permit the host to reopen its same state
        // without connecting or issuing a pairing callback.
        let reopened = LinkedDevice::prepare(&directory, |_| async {
            panic!("reopening a stopped fixture must not pair")
        })
        .await
        .unwrap();
        drop(reopened);
    }

    #[tokio::test]
    async fn initial_shutdown_never_connects() {
        let (_root, directory) = directory();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let transport = whatsapp_rust::transport::TokioWebSocketTransportFactory::new()
            .with_url(format!("ws://{address}/ws"));
        let device = LinkedDevice::prepare_inner(
            &directory,
            |_| async { panic!("fixture never pairs a real device") },
            transport,
            Some((2, 3000, 0)),
        )
        .await
        .unwrap();
        let (_stop, receiver) = watch::channel(true);
        let mut observed = Vec::new();
        device.run(receiver, |state| observed.push(state)).await;
        assert_eq!(observed, [Health::Stopped]);
        assert!(
            tokio::time::timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err()
        );
    }
}
