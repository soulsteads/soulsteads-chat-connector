//! Native Matrix SDK support. The dedicated token restore API and the host
//! gateway API have separate admission contracts; the former is plaintext-only.

// Dependency features unify across the downstream build. Refuse an SDK
// that can start crypto recovery unless the host selected our E2EE feature.
// With that feature selected, the dedicated plaintext restore API is absent.
#[cfg(all(
    not(feature = "matrix-native-encryption"),
    any(
        all(unix, feature = "matrix-native"),
        feature = "matrix-native-gateway"
    )
))]
mod plaintext_build_guard {
    use matrix_sdk::Client;

    trait PlaintextOnlySdk {
        fn encryption(&self);
    }
    impl PlaintextOnlySdk for Client {
        fn encryption(&self) {}
    }
    // The inherent method exists only in e2e-encryption builds and returns
    // an Encryption handle, so feature unification breaks this exact type.
    const _: fn(&Client) = Client::encryption;
}

#[cfg(feature = "matrix-native-gateway")]
mod gateway;
#[cfg(feature = "matrix-native-gateway")]
pub use gateway::{
    GatewaySettings, MAX_TEXT_FILE_BYTES, MatrixClient, MatrixRoom, MatrixText, MatrixTextThread,
    Mentions, OpenedGateway, OwnedEventId, RoomFile, RoomMessage, RoomMessageEventContent,
    RoomMessageSubscription, RoomReaction, RoomReactionSubscription, SessionToken, SyncBatch,
    TextFileError, ThreadReply,
};

#[cfg(feature = "matrix-native-gateway")]
mod typing;
#[cfg(feature = "matrix-native-gateway")]
pub use typing::{TypingClient, TypingGuard, TypingManager};

#[cfg(all(
    unix,
    feature = "matrix-native",
    not(feature = "matrix-native-encryption")
))]
mod plaintext;
#[cfg(all(
    unix,
    feature = "matrix-native",
    not(feature = "matrix-native-encryption")
))]
pub use plaintext::{NativeMatrixSession, RestoreSession};
