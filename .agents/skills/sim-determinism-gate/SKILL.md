---
name: sim-determinism-gate
description: >-
  Verifies determinism and strict crate isolation in sim_core and net_protocol:
  scans for banned tokens (HashMap, f32, f64, bevy_render, thread_rng, non-test unwrap),
  runs sim_core unit tests, and checks workspace clippy with warnings denied.
---

# Simulation Determinism Gate

Run this gate after any change to `crates/sim_core` or `crates/net_protocol` before finishing the task.

## Steps

1. **Verify `crates/sim_core/Cargo.toml` dependencies:**
   - Confirm `sim_core` has **zero** rendering, windowing, audio, or networking dependencies (`bevy`, `bevy_render`, `bevy_sprite`, `bevy_ecs_tilemap`, `lightyear`, etc.).

2. **Scan `crates/sim_core/src` (and `crates/net_protocol/src`) for banned tokens:**
   Run a recursive grep/ripgrep check:
   ```bash
   rg -n '\b(HashMap|HashSet|f32|f64|thread_rng|bevy_render|bevy_sprite|bevy_ecs_tilemap|lightyear)\b' crates/sim_core/src
   rg -n '\b(HashMap|HashSet|f32|f64|thread_rng|bevy_render|bevy_sprite|bevy_ecs_tilemap)\b' crates/net_protocol/src
   ```
   Also verify `.unwrap()` does not appear in non-test production modules of `crates/sim_core/src` or `crates/net_protocol/src`.

3. **Run deterministic simulation tests:**
   ```bash
   cargo test -p sim_core
   ```

4. **Run strict workspace lints:**
   ```bash
   cargo clippy --workspace --all-targets -- -D warnings
   ```

## Pass Criteria

- Zero banned token matches in `crates/sim_core/src` (and zero non-netcode banned tokens in `crates/net_protocol/src`).
- `cargo test -p sim_core` exits `0` with all tests passing.
- `cargo clippy --workspace --all-targets -- -D warnings` exits `0` with zero warnings.
