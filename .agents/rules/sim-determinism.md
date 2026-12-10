---
trigger: glob
globs: "crates/sim_core/**/*.rs, crates/net_protocol/**/*.rs"
---

# Simulation Determinism Rules

Code in `crates/sim_core` and `crates/net_protocol` must remain bit-for-bit deterministic across platforms, hosts, and headless servers.

## Banned Patterns (Non-Test Code)

- **No non-deterministic maps/sets:** `HashMap` and `HashSet` (including `std::collections::HashMap`, `std::collections::HashSet`, and randomized hashers) are banned.
- **No floating-point arithmetic:** `f32` and `f64` are banned in `sim_core` and protocol state types to prevent cross-CPU rounding drift.
- **No OS-seeded/thread-local RNG:** `rand::thread_rng()`, `rand::random()`, and non-deterministic entropy sources are banned.
- **No `.unwrap()` in non-test code:** Propagate errors with `Result` and `?`, or handle missing values explicitly. Test-only code inside `#[cfg(test)]` or `tests/` may use assertions/expects.
- **No rendering or networking leaks in `sim_core`:** Never import `bevy_render`, `bevy_sprite`, `bevy_ecs_tilemap`, `lightyear`, or wall-clock `std::time::Instant` / `SystemTime` inside simulation logic.

## Required Patterns

- **Ordered collections:** Use `std::collections::BTreeMap` and `std::collections::BTreeSet` (or deterministic slot-indexed `Vec` tables) so iteration and serialization order never vary.
- **Fixed-point milli-units:** Represent fractional quantities (rates, prices, progress, coordinates, durations) using `i64` milli-units where `1_000 == 1.000`, using explicit `checked_*` or `saturating_*` arithmetic.
- **Seeded CSPRNG:** Use `rand_chacha::ChaCha8Rng` seeded explicitly from simulation state/config.
- **Atomic command execution:** All simulation mutations must pass through `SimWorld::apply_command(&mut self, cmd: ...)`:
  1. Validate every precondition before mutating any field.
  2. Return `Err(...)` without partial state changes if validation fails.
  3. Commit deterministically and update/verify state digests via `blake3` when hashing world state.
