//! Opt-in plaintext Matrix SDK session restoration. This is not a chat transport
//! yet: there is no sync, join, send, login, or credential persistence API.
//! The caller owns admission, session credentials and the private state root.
use crate::Error;
use matrix_sdk::{
    Client, SessionMeta, SessionTokens,
    authentication::matrix::MatrixSession,
    config::RequestConfig,
    reqwest::{self, Url},
    ruma::{
        OwnedDeviceId, OwnedUserId,
        api::{
            IncomingResponseExt, OutgoingRequestExt,
            auth_scheme::SendAccessToken,
            client::{account::whoami, discovery::get_supported_versions},
        },
    },
    store::RoomLoadSettings,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};

const MARKER: &str = "matrix-native-session.sha256";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_IDENTITY_RESPONSE: usize = 64 * 1024;

/// Host-provided, expected token identity. These values are admission
/// constraints, not a substitute for the server's authenticated whoami.
pub struct RestoreSession<'a> {
    pub homeserver: &'a str,
    pub access_token: &'a str,
    pub expected_user_id: &'a str,
    pub expected_device_id: &'a str,
    /// A pre-existing, owner-only, physical directory reserved for this
    /// session, reached through trusted physical ancestors. A legacy or
    /// encrypted SDK directory is not imported.
    pub private_state: &'a Path,
    /// Encryption is not yet supported by this native session API.
    pub require_encryption: bool,
}

/// Opaque authenticated native SDK session, bound to its verified identity.
/// No SDK types, credential values or raw transport errors are exposed.
pub struct NativeMatrixSession {
    client: Client,
}

impl NativeMatrixSession {
    /// Restore a token session only; no password fallback, login, discovery,
    /// sync, join or send. Never creates the caller's state directory.
    pub async fn restore(input: RestoreSession<'_>) -> Result<Self, Error> {
        if input.require_encryption {
            return Err(Error::Unsupported);
        }
        let base = checked_base(input.homeserver)?;
        let user: OwnedUserId = input
            .expected_user_id
            .try_into()
            .map_err(|_| Error::Configuration)?;
        let device: OwnedDeviceId = input.expected_device_id.into();
        if device.as_str().is_empty()
            || device.as_str().len() > 255
            || device.as_str().chars().any(char::is_control)
            || input.access_token.is_empty()
            || input.access_token.len() > 4096
            || !input
                .access_token
                .bytes()
                .all(|byte| byte.is_ascii_graphic())
        {
            return Err(Error::Configuration);
        }
        let marker = identity_marker(&base, user.as_str(), device.as_str());
        let create_marker = check_private_state(input.private_state, &marker)?;
        let http = reqwest::Client::builder()
            .https_only(!cfg!(test))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(REQUEST_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| Error::Configuration)?;
        // Use the SDK's typed versions and whoami protocol, with capped
        // response bodies, before opening or modifying on-disk state.
        let verified = token_identity(&base, &http, input.access_token).await?;
        if verified.user_id != user || verified.device_id.as_ref() != Some(&device) {
            return Err(Error::Authentication);
        }
        // Recheck the directory after network activity. The owner is expected
        // to keep exclusive control of this private path throughout use.
        if check_private_state(input.private_state, &marker)? != create_marker {
            return Err(Error::Configuration);
        }
        if create_marker {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(input.private_state.join(MARKER))
                .map_err(|_| Error::Configuration)?;
            file.write_all(marker.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|_| Error::Configuration)?;
        }
        let client = builder(&base, http)
            .sqlite_store(input.private_state, None)
            .build()
            .await
            .map_err(|_| Error::Configuration)?;
        client
            .matrix_auth()
            .restore_session(
                MatrixSession {
                    meta: SessionMeta {
                        user_id: user,
                        device_id: device,
                    },
                    tokens: SessionTokens {
                        access_token: input.access_token.to_owned(),
                        refresh_token: None,
                    },
                },
                RoomLoadSettings::default(),
            )
            .await
            .map_err(|_| Error::Authentication)?;
        Ok(Self { client })
    }

    pub fn user_id(&self) -> &str {
        self.client
            .user_id()
            .expect("authenticated session")
            .as_str()
    }

    pub fn device_id(&self) -> &str {
        self.client
            .device_id()
            .expect("authenticated session")
            .as_str()
    }
}

fn checked_base(origin: &str) -> Result<Url, Error> {
    let url = Url::parse(origin).map_err(|_| Error::Configuration)?;
    if (url.scheme() != "https"
        && !(cfg!(test) && url.scheme() == "http" && url.host_str() == Some("127.0.0.1")))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Configuration);
    }
    Ok(url)
}

fn builder(base: &Url, http: reqwest::Client) -> matrix_sdk::ClientBuilder {
    Client::builder()
        .homeserver_url(base.as_str())
        .disable_well_known_lookup(true)
        .respect_login_well_known(false)
        .request_config(
            RequestConfig::new()
                .disable_retry()
                .timeout(REQUEST_TIMEOUT),
        )
        .http_client(http)
}

async fn token_identity(
    base: &Url,
    http: &reqwest::Client,
    token: &str,
) -> Result<whoami::v3::Response, Error> {
    let request = get_supported_versions::Request::new()
        .try_into_http_request::<Vec<u8>>(base.as_str(), SendAccessToken::None, ())
        .map_err(|_| Error::Configuration)?;
    let (status, bytes) = bounded_identity_response(http, request).await?;
    let versions = get_supported_versions::Response::try_from_http_response(
        http::Response::builder()
            .status(status)
            .body(bytes.as_slice())
            .map_err(|_| Error::Payload)?,
    )
    .map_err(|_| Error::Payload)?
    .as_supported_versions();
    let request = whoami::v3::Request::new()
        .try_into_http_request::<Vec<u8>>(
            base.as_str(),
            SendAccessToken::Always(token),
            std::borrow::Cow::Borrowed(&versions),
        )
        .map_err(|_| Error::Configuration)?;
    let (status, bytes) = bounded_identity_response(http, request).await?;
    let response = http::Response::builder()
        .status(status)
        .body(bytes.as_slice())
        .map_err(|_| Error::Payload)?;
    whoami::v3::Response::try_from_http_response(response).map_err(|_| Error::Payload)
}

async fn bounded_identity_response(
    http: &reqwest::Client,
    request: http::Request<Vec<u8>>,
) -> Result<(http::StatusCode, Vec<u8>), Error> {
    let mut request = reqwest::Request::try_from(request).map_err(|_| Error::Configuration)?;
    if let Some(header) = request
        .headers_mut()
        .get_mut(reqwest::header::AUTHORIZATION)
    {
        header.set_sensitive(true);
    }
    let mut response = http.execute(request).await.map_err(|_| Error::Transport)?;
    let status = response.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(Error::Authentication);
    }
    if !status.is_success() {
        return Err(Error::Rejected(status.as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_IDENTITY_RESPONSE as u64)
    {
        return Err(Error::Payload);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > MAX_IDENTITY_RESPONSE - bytes.len() {
            return Err(Error::Payload);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((status, bytes))
}

// No token, password or other secret participates in this marker; it only
// prevents accidentally binding a previously created state store to a different
// host/account/device. It is not a cryptographic authentication mechanism.
fn identity_marker(base: &Url, user: &str, device: &str) -> String {
    let mut digest = Sha256::new();
    for part in [base.as_str(), user, device] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

const STATE_DATABASES: [&str; 3] = [
    "matrix-sdk-state.sqlite3",
    "matrix-sdk-event-cache.sqlite3",
    "matrix-sdk-media.sqlite3",
];

fn sqlite_sidecar(name: &str) -> bool {
    STATE_DATABASES.iter().any(|base| {
        ["-wal", "-shm", "-journal"]
            .iter()
            .any(|suffix| name.strip_suffix(suffix) == Some(*base))
    })
}

fn check_private_state(path: &Path, marker: &str) -> Result<bool, Error> {
    let uid = rustix::process::geteuid().as_raw();
    let metadata = fs::symlink_metadata(path).map_err(|_| Error::Configuration)?;
    if !path.is_absolute()
        || fs::canonicalize(path).map_err(|_| Error::Configuration)? != path
        || !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o077 != 0
    {
        return Err(Error::Configuration);
    }
    // SQLite opens files by pathname. A private leaf alone is insufficient
    // if an unrelated user can replace an ancestor entry. All directories
    // must be physical and owned by root or this effective user. A root-owned
    // sticky directory (such as the physical /tmp) permits shared creation
    // but protects existing entries owned by root or this user from removal
    // or renaming by unrelated users. Every child is checked independently.
    for ancestor in path.ancestors().skip(1) {
        let info = fs::symlink_metadata(ancestor).map_err(|_| Error::Configuration)?;
        let root_sticky = info.uid() == 0 && info.mode() & 0o1000 != 0;
        if !info.is_dir()
            || (info.uid() != 0 && info.uid() != uid)
            || (info.mode() & 0o022 != 0 && !root_sticky)
        {
            return Err(Error::Configuration);
        }
    }
    let mut marker_present = false;
    let mut sdk_files = false;
    // The exact SDK stores only these SQLite databases and journal files in
    // this dedicated location. Refuse legacy or encrypted state and links.
    for entry in fs::read_dir(path).map_err(|_| Error::Configuration)? {
        let entry = entry.map_err(|_| Error::Configuration)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or(Error::Configuration)?;
        let info = match fs::symlink_metadata(entry.path()) {
            Ok(info) => info,
            // A closing SDK SQLite pool may remove its own transient sidecar.
            // No other missing/unknown path is admitted.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && sqlite_sidecar(name) => {
                continue;
            }
            Err(_) => return Err(Error::Configuration),
        };
        if !info.is_file() || info.uid() != uid || info.nlink() != 1 {
            return Err(Error::Configuration);
        }
        if name == MARKER {
            if info.mode() & 0o077 != 0
                || info.len() != 64
                || fs::read_to_string(entry.path()).map_err(|_| Error::Configuration)? != marker
            {
                return Err(Error::Configuration);
            }
            marker_present = true;
        } else if STATE_DATABASES.contains(&name) || sqlite_sidecar(name) {
            sdk_files = true;
        } else {
            return Err(Error::Configuration);
        }
    }
    if sdk_files && !marker_present {
        return Err(Error::Configuration);
    }
    Ok(!marker_present)
}

#[cfg(test)]
#[path = "../../tests/unit/matrix_native.rs"]
mod tests;
