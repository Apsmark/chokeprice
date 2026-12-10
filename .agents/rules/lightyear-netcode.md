---
trigger: model_decision
description: Networking, command replication, host-client co-op, headless server, and desync debugging with Lightyear 0.31.
---

# Lightyear 0.31 Netcode Rules

Multiplayer synchronization uses **Lightyear `0.31`** with deterministic simulation lockstep/command replication.

## Command Replication Over Entity Spam

- Replicate **player commands and authoritative tick/checksum acks** defined in `crates/net_protocol`, NOT raw per-belt-item or per-machine ECS entity replication.
- Keep wire messages compact (`serde` + `postcard`) and deterministic so bandwidth stays flat even as factories scale to thousands of active machines and belt items.

## Host-Client & Headless Parity

- `crates/net_protocol` and `crates/sim_core` must remain agnostic to whether the server runs inside:
  - `server_headless` (dedicated headless server without rendering/windowing), or
  - `client_bevy` (host-client co-op session acting as both authoritative host and local player).
- Never duplicate command validation logic between `server_headless` and `client_bevy`; both drive `SimWorld::apply_command`.

## `lightyear_debug` JSONL Desync Logging

- When debugging replication or determinism issues under `lightyear_debug`, emit structured **JSONL** logs (one JSON object per line under `logs/`) recording at minimum:
  - `tick` (`u64`)
  - `role` (`"host"`, `"client"`, or `"headless_server"`)
  - `peer_id`
  - `command_hash` (optional `blake3` hex)
  - `state_hash` (`blake3` hex digest of `SimWorld`)
- Diff host vs. client JSONL files at the first diverging `tick` to isolate non-determinism or dropped commands before inspecting rendering.
