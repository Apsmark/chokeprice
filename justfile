set shell := ["bash", "-euo", "pipefail", "-c"]

# List available recipes
default:
    @just --list

# Type-check the entire workspace
check:
    cargo check --workspace

# Type-check client_bevy with Bevy Remote Protocol enabled (Linux requires alsa-lib-devel)
check-brp:
    cargo check -p client_bevy --features dev-brp

# Run deterministic simulation unit tests
test-sim:
    cargo test -p sim_core

# Format check and strict clippy across all targets
lint:
    cargo fmt --check
    cargo clippy --workspace --all-targets -- -D warnings

# Run the Bevy client
run:
    cargo run -p client_bevy

# Run the Bevy client with Bevy Remote Protocol enabled (Linux requires alsa-lib-devel)
run-brp:
    cargo run -p client_bevy --features dev-brp

# Placeholder: launch headless host + client side-by-side for co-op testing
dev-coop:
    @echo "Launching headless server + Bevy client (Phase 0 stub placeholder)..."
    trap 'kill 0' EXIT; \
    cargo run -p server_headless & \
    cargo run -p client_bevy
