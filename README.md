# Chokeprice

An open-source isometric ASCII factory & rival economic strategy prototype by **Apsmark**, built with Rust and Bevy.

> **Status:** Phase 0 repository foundation (minimal compiling crate stubs; simulation, rendering, and netcode logic are intentionally deferred).

## Architecture

| Crate | Path | Responsibility |
|---|---|---|
| `sim_core` | `crates/sim_core` | Deterministic fixed-point (`i64` milli-units) factory & economic simulation |
| `net_protocol` | `crates/net_protocol` | Shared commands, channels, and checksum/snapshot wire contracts |
| `client_bevy` | `crates/client_bevy` | Bevy 0.20 isometric ASCII client, input, and read-only sim mirror |
| `server_headless` | `crates/server_headless` | Dedicated headless Lightyear server driving `sim_core` |

## Licensing (Three-Layer Model)

| Layer | Scope | License | Details |
|---|---|---|---|
| **Source Code** | All `.rs` files, build scripts, and tooling | **MPL-2.0** | [LICENSE](LICENSE) |
| **Game Assets** | Art, audio, tilesets, handcrafted planets/scenarios under `assets/` | **All Rights Reserved** | [assets/LICENSE-ASSETS](assets/LICENSE-ASSETS) |
| **Branding** | **Apsmark** and **Chokeprice** names, logos, and marks | **Reserved** | [TRADEMARKS.md](TRADEMARKS.md) |

Code forks (including commercial forks) are welcome under MPL-2.0 provided the fork is renamed and Apsmark/Chokeprice branding and reserved assets are removed.

## Quickstart

Requires **Rust 1.97.1+** (Edition 2024) and [`just`](https://github.com/casey/just).
On Linux, `--features dev-brp` (via `bevy_remote` -> `bevy_audio`) and `--features audio` require ALSA development headers (`alsa-lib-devel` on Fedora, `libasound2-dev` on Debian/Ubuntu).

```bash
just check      # Cargo check across the workspace
just test-sim   # Run deterministic simulation tests in sim_core
just lint       # Run rustfmt check and clippy across all targets with -D warnings
just run        # Launch client_bevy (or `just run-brp` for dev-brp)
just dev-coop   # Launch headless server + client side-by-side (placeholder)
```
