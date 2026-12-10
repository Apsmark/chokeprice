# Apsmark / Chokeprice — Engineering Philosophy & Agent Contract

Repository operating contract for **Apsmark/chokeprice**, an open-source, realism-first, isometric ASCII factory and rival economic strategy game built in Rust and Bevy.

---

## 1. Core Development Philosophy

Every architectural decision, PR, and AI-generated change must honor these six principles:

1. **Minimalist & Solo-Maintainable:** Optimize for a single developer's cognitive budget. Prefer small, composable modules, flat data structures, and boring, obvious Rust over clever abstractions or premature frameworks.
2. **Gameplay & Playability Over Visuals:** Visuals stay crisp, readable ASCII/CP437 glyphs on isometric diamonds. Never spend complexity on shaders, 3D pipelines, or art tooling when core mechanics, economic tension, or UX responsiveness can be improved instead. Keep rendering cleanly decoupled so richer tilesets can be swapped in later.
3. **Realism First, Arcade Later:** Model real physical and economic constraints first—finite throughput, planetary solar/gravity/terrain limits, genuine supply-and-demand price elasticity, and territorial scarcity. A grounded, realistic simulation can always be tuned into a faster arcade mode via data files later; an arcade hack cannot be retrofitted into realism.
4. **Exclusively ECS & Data-Driven Development (DDD):**
   * **Bevy ECS Everywhere in Engine/Client/Server:** Use Components (pure data), Resources (global singletons), Systems (pure stateless functions), Messages (`MessageReader`/`MessageWriter`), and Observers (`On<T>`). Zero OOP inheritance hierarchies or god-objects.
   * **Data-Oriented `sim_core`:** `sim_core` remains a pure-Rust, zero-engine-dependency crate structured in strict Data-Oriented / ECS-aligned style (flat deterministic tables, pure step systems operating on plain data structs).
   * **Data-Driven Content:** All domain numbers—planets, terrain densities, building costs, throughput caps, recipes, and market curves—live in declarative `.ron` files under `assets/`, never hardcoded in gameplay logic.
5. **High Performance by Standard Practice:** Use cache-friendly flat arrays/tables, integer fixed-point math (`i64` milli-units), dirty-flag caching for graph/network recomputation, and zero-allocation hot paths in 10 Hz ticks and 60 FPS render syncs.
6. **Complete, Zero-Friction QoL:** Complex strategy must feel effortless to operate. Eliminate repetitive manual chores (drag-to-route, blueprints, instant visual bottleneck alerts, live top-bar telemetry) so players focus on decisions, not clicks.

---

## 2. Toolchain & Pinned Stack

* **Rust:** `1.97.1+` (Edition `2024`, workspace `resolver = "3"`)
* **Engine:** `bevy = "0.20.1"`
* **Tilemap:** `bevy_ecs_tilemap = "0.20.0"`
* **Netcode:** `lightyear = "0.31"`
* **Serialization & Determinism:** `serde`, `postcard`, `ron`, `rand_chacha`, `blake3`
* **Workspace Lints:** `unsafe_code = "deny"`, `clippy::unwrap_used = "deny"`, `clippy::correctness = "deny"`

---

## 3. Strict Crate Boundaries

| Crate | Allowed Scope | Forbidden Dependencies |
| :--- | :--- | :--- |
| `crates/sim_core` | Pure deterministic Data-Oriented simulation, fixed-point `i64` milli-unit math, seeded `ChaCha8Rng`, `.ron` data loaders, `blake3` state hashing | **Zero** rendering, windowing, audio, or networking crates (`bevy`, `bevy_render`, `bevy_ecs_tilemap`, `lightyear`, `Instant`/`SystemTime`) |
| `crates/net_protocol` | Shared `PlayerCommand`, Lightyear channels, `WorldSnapshot`, checksums, JSONL desync logger | **Zero** rendering, windowing, or GPU dependencies |
| `crates/client_bevy` | Bevy 0.20 ECS isometric ASCII renderer, camera, input, QoL HUD, read-only mirror of `sim_core`, Lightyear client/host-client wiring, `dev-brp` | Direct mutation of authoritative `SimWorld` outside command dispatch; exposing `dev-brp` in default/release features |
| `crates/server_headless` | Dedicated headless Lightyear server driving `AuthoritativeSimWorld` | **Zero** rendering, windowing, or audio dependencies |

---

## 4. Mandatory Coding & Workflow Rules

1. **Backlog-Driven Execution:** Every feature or fix must map to a User Story (`HU-XXX`) in `docs/USER_STORIES.md` and satisfy its Acceptance Criteria before being marked complete.
2. **SPDX License Header:** Every `.rs`, `.py`, and `.sh` file **must** begin on line 1 (or line 2 after shebang) with:
   ```rust
   // SPDX-License-Identifier: MPL-2.0
   ```
3. **Verify Live Docs via Context7:** Before writing code against unfamiliar APIs in `bevy 0.20.1`, `bevy_ecs_tilemap 0.20.0`, or `lightyear 0.31`, query the `context7` MCP (`resolve-library-id` + `query-docs`). Never guess legacy Bevy 0.14–0.18 patterns.
4. **Strict Determinism (`sim_core` & `net_protocol`):**
   * Use `BTreeMap` / `BTreeSet` (never `HashMap` / `HashSet`).
   * Use `i64` milli-units (`1_000 == 1.000`) with `checked_*` / `saturating_*` math and `i128` intermediates (never `f32` / `f64`).
   * All mutations enter atomically via `SimWorld::apply_command`—validate all preconditions before mutating any field.
5. **Three-Layer Legal Hygiene:** Code is `MPL-2.0` (`LICENSE`); `assets/` is All Rights Reserved (`assets/LICENSE-ASSETS`); **Apsmark** and **Chokeprice** marks are reserved (`TRADEMARKS.md`). Keep unit tests self-contained or clearly separated so MPL-2.0 code remains cleanly testable.
6. **Flat Antigravity Layout:** Keep rules in `.agents/rules/*.md` (with valid snake_case YAML `trigger:` frontmatter) and skills in `.agents/skills/<name>/SKILL.md`. Do not create `.agents/workflows/`.

---

## 5. Definition of Done (Verification Gate)

No task is complete until all applicable checks pass:

1. `cargo fmt --check`
2. `cargo test --workspace` (including `sim_core` 1,000-tick parity and `server_headless` UDP co-op lockstep tests)
3. `cargo check --workspace` and `cargo check -p client_bevy --features dev-brp`
4. `cargo clippy --workspace --all-targets -- -D warnings`
5. Run the `sim-determinism-gate` skill whenever `crates/sim_core` or `crates/net_protocol` changes.
6. Run the `brp-visual-smoke` skill whenever `crates/client_bevy` visuals, tilemaps, camera, or HUD change.
7. Update the corresponding `HU-XXX` status in `docs/USER_STORIES.md` once its Acceptance Criteria are verified.