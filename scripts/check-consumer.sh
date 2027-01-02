#!/usr/bin/env bash
# Exercise a locally built .crate archive as a dependency, not a workspace member.
set -euo pipefail

if [[ $# != 1 || ! -f "$1" ]]; then
    echo "Usage: bash scripts/check-consumer.sh target/package/soulsteads-chat-connector-<version>.crate" >&2
    exit 2
fi

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/crate" "$scratch/consumer/src/bin" "$scratch/consumer/tests"
tar -xzf "$1" -C "$scratch/crate" --strip-components=1
crate="$scratch/crate"
consumer="$scratch/consumer"
# Avoid rebuilding all transitive dependencies in a throwaway target directory.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"

# A downstream app's only chat dependency is this crate, even with all eleven adapters.
boundary="$scratch/boundary"
mkdir -p "$boundary/src"
cat > "$boundary/Cargo.toml" <<'TOML'
[package]
name = "chat-dependency-boundary"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
soulsteads-chat-connector = { path = "../crate", default-features = false, features = ["telegram", "slack", "discord", "mattermost", "matrix", "whatsapp", "web", "teams", "google-chat", "wechat", "wechat-personal"] }
TOML
cat > "$boundary/src/lib.rs" <<'RS'
use soulsteads_chat_connector::{Chat, Error, Message, Receipt, Turn, AgentEvent, ToolDisplay};
pub use soulsteads_chat_connector::matrix_typing::{TypingClient, TypingManager};
use std::sync::Arc;

pub fn require_all_adapters_to_implement_the_shared_api() {
    fn check<T: Chat>() {}
    check::<soulsteads_chat_connector::telegram::Telegram>();
    check::<soulsteads_chat_connector::slack::Slack>();
    check::<soulsteads_chat_connector::discord::Discord>();
    check::<soulsteads_chat_connector::mattermost::Mattermost>();
    check::<soulsteads_chat_connector::matrix::Matrix>();
    check::<soulsteads_chat_connector::whatsapp::WhatsApp>();
    check::<soulsteads_chat_connector::web::WebChat>();
    check::<soulsteads_chat_connector::google_chat::GoogleChat>();
    check::<soulsteads_chat_connector::wechat::WeChat>();
    check::<soulsteads_chat_connector::wechat_personal::PersonalWeChat>();
}

pub fn check_teams_transport<T: soulsteads_chat_connector::teams::TeamsTransport>() {
    fn check<C: Chat>() {}
    check::<soulsteads_chat_connector::teams::Teams<T>>();
}

pub async fn relay(chat: Arc<dyn Chat>, original: &Message, reply: &str) -> Result<Receipt, Error> {
    chat.respond_in_context(original, reply).await
}

pub async fn format_agent_turn(chat: Arc<dyn Chat>, original: &Message, reply: &str) -> Result<(), Error> {
    let mut turn = Turn::new(chat.as_ref(), original, ToolDisplay::default());
    turn.handle(AgentEvent::Final(reply)).await?;
    Ok(())
}
RS
cp "$crate/Cargo.lock" "$boundary/Cargo.lock"
cargo check --offline --manifest-path "$boundary/Cargo.toml"
dependency_tree="$(cargo tree --offline --locked --manifest-path "$boundary/Cargo.toml" --edges normal --depth 1 --prefix none --format '{p}')"
if ! awk 'NR == 2 && $1 == "soulsteads-chat-connector" { found = 1 } END { exit !(NR == 2 && found) }' <<< "$dependency_tree"; then
    printf 'Unexpected direct consumer dependencies:\n%s\n' "$dependency_tree" >&2
    exit 1
fi
printf 'All eleven adapters implement Chat with a single direct SDK dependency.\n'


# Compile the separately selected native Matrix session facade without
# exposing a direct Matrix SDK dependency or starting a network session.
native="$scratch/matrix-native"
mkdir -p "$native/src"
cat > "$native/Cargo.toml" <<'TOML'
[package]
name = "matrix-native-session-boundary"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
soulsteads-chat-connector = { path = "../crate", default-features = false, features = ["matrix-native"] }
TOML
cat > "$native/src/lib.rs" <<'RS'
use soulsteads_chat_connector::{Error, matrix_native::{NativeMatrixSession, RestoreSession}};
pub async fn restore_native(input: RestoreSession<'_>) -> Result<NativeMatrixSession, Error> {
    NativeMatrixSession::restore(input).await
}
RS
cp "$crate/Cargo.lock" "$native/Cargo.lock"
cargo check --offline --manifest-path "$native/Cargo.toml"
native_tree="$(cargo tree --offline --locked --manifest-path "$native/Cargo.toml" --edges normal --depth 1 --prefix none --format '{p}')"
if ! awk 'NR == 2 && $1 == "soulsteads-chat-connector" { found = 1 } END { exit !(NR == 2 && found) }' <<< "$native_tree"; then
    printf 'Unexpected direct native Matrix consumer dependencies:\n%s\n' "$native_tree" >&2
    exit 1
fi
printf 'The native Matrix session facade needs only the Connector as a direct SDK dependency.\n'

# Keep the existing exhaustive preparation-error match valid in downstream
# builds of the archived crate, not just in a workspace build.
linked="$scratch/whatsapp-linked-device"
mkdir -p "$linked/src"
cat > "$linked/Cargo.toml" <<'TOML'
[package]
name = "whatsapp-linked-device-compatibility"
version = "0.0.0"
edition = "2024"
publish = false

[features]
default = ["whatsapp-linked-device"]
whatsapp-linked-device = ["soulsteads-chat-connector/whatsapp-linked-device"]

[dependencies]
soulsteads-chat-connector = { path = "../crate", default-features = false }
TOML
cp "$crate/tests/whatsapp_linked_device_api.rs" "$linked/src/lib.rs"
cp "$crate/Cargo.lock" "$linked/Cargo.lock"
cargo test --offline --manifest-path "$linked/Cargo.toml"

# The host APIs must also be present together in the published archive.
# Match the Messaging feature sets with and without explicit Matrix E2EE.
# Do not unify the separate legacy plaintext restore facade into this fixture.
host="$scratch/host-provider-boundary"
mkdir -p "$host/src"
cat > "$host/Cargo.toml" <<'TOML'
[package]
name = "chat-host-provider-boundary"
version = "0.0.0"
edition = "2024"
publish = false

[features]
default = []
matrix-encryption = ["soulsteads-chat-connector/matrix-native-encryption"]

[dependencies]
soulsteads-chat-connector = { path = "../crate", default-features = false, features = ["bot-http", "chat-selection", "discord", "matrix", "mattermost", "slack-socket-mode", "telegram", "matrix-native-gateway", "whatsapp-linked-device"] }
TOML
cat > "$host/src/lib.rs" <<'RS'
// Compile against the same SDK-facing handles a host uses, without ever
// opening an account or starting a connection.
pub use soulsteads_chat_connector::{
    chat_selection::{ChatReference, discovery::{discover_chats, ChatPage, DiscoveryConnection}},
    chat_choice::{approval_reaction, parse_reply},
    discord::{HostGateway, HostPosts as DiscordPosts},
    matrix_native::{MatrixClient, MatrixRoom, MatrixText, MatrixTextThread, TypingManager},
    mattermost::{HostPosts as MattermostPosts, HostSocket},
    slack::{SlackHostSocket, SlackWebApi},
    telegram::{BotApi, BotTextFallback},
    whatsapp_linked_device::{GroupSelector, LinkedDevice, Reply},
};
RS
cp "$crate/Cargo.lock" "$host/Cargo.lock"
for mode in plaintext encrypted; do
    features=()
    if [[ "$mode" == encrypted ]]; then
        features=(--features matrix-encryption)
    fi
    cargo check --offline --no-default-features "${features[@]}" --manifest-path "$host/Cargo.toml"
    host_tree="$(cargo tree --offline --locked --no-default-features "${features[@]}" --manifest-path "$host/Cargo.toml" --edges normal --depth 1 --prefix none --format '{p}')"
    if ! awk 'NR == 2 && $1 == "soulsteads-chat-connector" { found = 1 } END { exit !(NR == 2 && found) }' <<< "$host_tree"; then
        printf 'Unexpected direct host consumer dependencies (%s Matrix):\n%s\n' "$mode" "$host_tree" >&2
        exit 1
    fi
    printf 'All six host providers compile from the archive (%s Matrix).\n' "$mode"
done

cat > "$consumer/Cargo.toml" <<'TOML'
[package]
name = "chat-consumer-smoke"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
soulsteads-chat-connector = { path = "../crate", default-features = false, features = ["telegram", "slack", "discord", "mattermost", "matrix", "whatsapp", "web", "teams", "google-chat", "wechat", "wechat-personal"] }
axum = "0.8"
tokio = { version = "1", features = ["macros", "net", "rt", "sync"] }

[dev-dependencies]
hmac = "0.12"
reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls"] }
serde_json = "1"
sha2 = "0.10"
TOML

mkdir -p "$consumer/src/bin/support"
cp "$crate/examples/support/seen.rs" "$consumer/src/bin/support/"
for provider in telegram telegram_deferred slack discord mattermost matrix whatsapp wechat_personal; do
    cp "$crate/examples/$provider.rs" "$consumer/src/bin/$provider.rs"
done
cp "$crate/tests/multi_provider.rs" "$crate/tests/web_host_provider.rs" "$consumer/tests/"
# Reuse the package's locked versions; Cargo updates the root dependency graph
# for the downstream app. No registry requests or provider accounts are needed.
cp "$crate/Cargo.lock" "$consumer/Cargo.lock"
cargo test --offline --all-targets --manifest-path "$consumer/Cargo.toml"
