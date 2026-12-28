//! Shared WebSocket transport for provider adapters and staged migrations.
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{Error as WireError, client::IntoClientRequest};

pub use tokio_tungstenite::tungstenite::{Message as Frame, protocol::WebSocketConfig};

pub type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

/// Safe diagnostics for the upgrade. Addresses, response bodies, request
/// headers and upstream error text are deliberately not retained.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConnectError {
    #[error("WebSocket upgrade rejected (HTTP {0})")]
    Http(u16),
    #[error("WebSocket transport connection failed")]
    Transport,
    #[error("WebSocket TLS handshake failed")]
    Tls,
    #[error("WebSocket protocol handshake failed")]
    Protocol,
}

/// Attempt a single upgrade to a provider-validated address. The caller owns
/// the timeout, destination validation, frame policy and reconnect behavior.
/// TLS uses bundled public WebPKI roots and standard hostname validation. No
/// process-wide Rustls provider or certificate settings are changed.
pub async fn connect(
    request: impl IntoClientRequest + Unpin,
    config: Option<WebSocketConfig>,
) -> Result<Socket, ConnectError> {
    let roots: rustls::RootCertStore = webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect();
    #[allow(
        deprecated,
        reason = "preserve the existing ring-only transport feature set"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| ConnectError::Tls)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let (socket, _) = tokio_tungstenite::connect_async_tls_with_config(
        request,
        config,
        false,
        Some(tokio_tungstenite::Connector::Rustls(Arc::new(tls))),
    )
    .await
    .map_err(|error| match error {
        WireError::Http(response) => ConnectError::Http(response.status().as_u16()),
        // Tokio Rustls wraps certificate validation errors in io::Error.
        WireError::Io(error)
            if error
                .get_ref()
                .is_some_and(|cause| cause.is::<rustls::Error>()) =>
        {
            ConnectError::Tls
        }
        WireError::Io(_) => ConnectError::Transport,
        WireError::Tls(_) => ConnectError::Tls,
        _ => ConnectError::Protocol,
    })?;
    Ok(socket)
}
