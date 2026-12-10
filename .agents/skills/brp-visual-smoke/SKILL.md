---
name: brp-visual-smoke
description: >-
  Launches client_bevy with dev-brp via the bevy_brp MCP server, queries ECS state,
  captures a window screenshot for visual inspection, reads logs, and cleanly shuts down.
---

# BRP Visual Smoke Check

Use this skill to visually verify `crates/client_bevy` via the `bevy_brp` MCP server whenever rendering, tilemap layers, camera framing, or UI changes.

## Prerequisites

- `client_bevy` exposes the `dev-brp` Cargo feature gating `RemotePlugin::default()` and `BrpExtrasPlugin` (and `[workspace.metadata.dev]` lists `features = ["client_bevy/dev-brp"]` so `brp_launch` enables it automatically in debug builds).
- The `bevy_brp` MCP server (`bevy_brp_mcp`) is connected in your environment.

## Steps

1. **Launch `client_bevy` via BRP:**
   - Call `brp_launch` targeting `client_bevy` (debug profile; ensure `dev-brp` is enabled).

2. **Wait for initialization & inspect ECS world:**
   - Call `world_query` to confirm core entities spawned (for example `bevy_camera::camera::Camera` / `Camera2d`, tilemap layers, or root UI/HUD markers) without missing components.

3. **Capture and inspect screenshot:**
   - Call `brp_extras_screenshot` (BRP method `brp_extras/screenshot`) saving to `/tmp/chokeprice-smoke.png`.
   - Call `read_file` on `/tmp/chokeprice-smoke.png` to visually confirm the window rendered cleanly (no black frame, clipped UI, or misaligned isometric layers).

4. **Check application logs:**
   - Call `brp_read_log` (`read_log`) on the launched log path to verify there are no panics, asset load failures, or Bevy schedule conflicts (`B0001`/`B0002`).

5. **Clean shutdown:**
   - Call `brp_shutdown` (BRP method `brp_extras/shutdown`) so no background `client_bevy` process remains running.
