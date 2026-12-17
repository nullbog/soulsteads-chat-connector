#!/usr/bin/env bash
# Exercise a locally built .crate archive as a dependency, not a workspace member.
set -euo pipefail

if [[ $# != 1 || ! -f "$1" ]]; then
    echo "Usage: bash scripts/check-consumer.sh target/package/soulsteads-chat-<version>.crate" >&2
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

cat > "$consumer/Cargo.toml" <<'TOML'
[package]
name = "chat-consumer-smoke"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
soulsteads-chat = { path = "../crate", default-features = false, features = ["telegram", "slack", "discord", "mattermost", "matrix", "whatsapp", "web"] }
axum = "0.8"
tokio = { version = "1", features = ["macros", "net", "rt", "sync"] }

[dev-dependencies]
hmac = "0.12"
reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls"] }
serde_json = "1"
sha2 = "0.10"
TOML

for provider in telegram telegram_deferred slack discord mattermost matrix whatsapp; do
    cp "$crate/examples/$provider.rs" "$consumer/src/bin/$provider.rs"
done
cp "$crate/tests/multi_provider.rs" "$crate/tests/web_host_provider.rs" "$consumer/tests/"
# Reuse the package's locked versions; Cargo updates the root dependency graph
# for the downstream app. No registry requests or provider accounts are needed.
cp "$crate/Cargo.lock" "$consumer/Cargo.lock"
cargo test --offline --all-targets --manifest-path "$consumer/Cargo.toml"
