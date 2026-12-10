# Chokeprice Agent Guide

Repository foundation for **Apsmark/chokeprice**, an open-source isometric ASCII factory & rival economic strategy prototype.

## Toolchain & Pinned Stack

- **Rust:** `1.97.1+` (Edition `2024`, workspace `resolver = "3"`)
- **Engine:** `bevy = "0.20.1"`
- **Tilemap:** `bevy_ecs_tilemap = "0.20.0"`
- **Netcode:** `lightyear = "0.31"`
- **Serialization & Determinism:** `serde`, `postcard`, `ron`, `rand_chacha`, `blake3`

## Strict Crate Boundaries

| Crate | Allowed Scope | Forbidden Dependencies |
|---|---|---|
| `crates/sim_core` | Pure deterministic simulation, fixed-point math (`i64` milli-units), RNG, state hashing | **Zero** rendering, windowing, audio, or networking crates (`bevy_render`, `bevy_sprite`, `bevy_ecs_tilemap`, `bevy_winit`, `lightyear`, etc.) |
| `crates/net_protocol` | Shared commands, channels, snapshots, and checksum wire types | **Zero** rendering, windowing, or GPU dependencies |
| `crates/client_bevy` | Bevy 0.20 isometric ASCII rendering, input, UI, audio, read-only mirror of `sim_core`, Lightyear client/host-client wiring, `dev-brp` | Direct mutation of authoritative `sim_core` state outside command dispatch |
| `crates/server_headless` | Dedicated headless Lightyear server driving `sim_core` | **Zero** rendering, windowing, or audio dependencies |

## Mandatory Coding & Workflow Rules

1. **SPDX License Header:** Every `.rs` file in the repository **must** begin on line 1 with:
   ```rust
   // SPDX-License-Identifier: MPL-2.0
   ```
2. **Mandatory Context7 Lookup:** Before writing code against unfamiliar APIs in `bevy` (`0.20.1`), `bevy_ecs_tilemap` (`0.20.0`), or `lightyear` (`0.31`), query the `context7` MCP server (`resolve-library-id` + `query-docs`) instead of guessing from outdated training data.
3. **Prototype Scope Lock:** Implement strictly what the current phase or task requests. Do not invent speculative gameplay mechanics, premature optimizations, or unrequested networking/rendering layers ahead of schedule.
4. **Legal & Asset Separation:** Code is MPL-2.0 (`LICENSE`). Assets under `assets/` are All Rights Reserved (`assets/LICENSE-ASSETS`). Branding is governed by `TRADEMARKS.md`. Never embed reserved branding or commercial asset claims into MPL-2.0 code headers.
5. **No Legacy Workflows:** Keep Antigravity customizations flat under `.agents/rules/*.md` and `.agents/skills/<name>/SKILL.md`. Do not create `.agents/workflows/`.

## Definition of Done

Before considering any code change complete, verify all applicable checks pass cleanly:

1. `cargo fmt --check`
2. `cargo test -p sim_core`
3. `cargo check --workspace` (and `cargo check -p client_bevy --features dev-brp` when touching `client_bevy`)
4. `cargo clippy --workspace --all-targets -- -D warnings`
5. Run the `sim-determinism-gate` skill whenever `crates/sim_core` or `crates/net_protocol` changes.
6. Run the `brp-visual-smoke` skill whenever `crates/client_bevy` visuals, camera, tilemaps, or UI change.
