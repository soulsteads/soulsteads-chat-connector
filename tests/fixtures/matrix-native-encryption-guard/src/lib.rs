// This consumer deliberately unifies the SDK encryption feature. It must not
// compile either plaintext-only entry point. This code is never run.
#[cfg(feature = "legacy")]
use soulsteads_chat_connector::{
    Error,
    matrix_native::{NativeMatrixSession, RestoreSession},
};

#[cfg(feature = "legacy")]
pub async fn restore(input: RestoreSession<'_>) -> Result<NativeMatrixSession, Error> {
    NativeMatrixSession::restore(input).await
}

#[cfg(feature = "gateway")]
pub use soulsteads_chat_connector::matrix_native::MatrixClient;
