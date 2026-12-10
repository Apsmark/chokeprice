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

# Run the dedicated headless authoritative server on UDP port 5000
run-server:
    cargo run -p server_headless -- --port 5000 --planet assets/planets/mars_prototype.ron

# Launch Host (P1) and Client (P2) windows side-by-side for local co-op testing
dev-coop:
    cargo build -p client_bevy
    trap 'kill 0' EXIT; \
    cargo run -p client_bevy -- --host --port 5000 --name P1 & \
    sleep 1; \
    cargo run -p client_bevy -- --join 127.0.0.1:5000 --name P2
