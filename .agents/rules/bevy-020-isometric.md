---
trigger: glob
globs: "crates/client_bevy/**/*.rs"
---

# Bevy 0.20 Isometric Client Rules

Code in `crates/client_bevy` handles presentation, input, audio, and read-only mirroring of `sim_core`.

## Bevy 0.20 Idioms

- **Required components over bundles:** Do not use removed legacy bundles (`Camera2dBundle`, `SpriteBundle`, etc.). Spawn root components (`Camera2d`, `Sprite`, `Transform`) and rely on Bevy 0.20 required components.
- **Messages & observers:** Use `MessageReader` / `MessageWriter` (`app.add_message::<T>()`) for buffered messages instead of removed `EventReader` / `EventWriter`, and `On<Add<T>>` / `On<PointerClick>` for lifecycle and picking observers.
- **State transitions & time:** Use `NextState::set_if_different(...)` to avoid redundant `OnExit`/`OnEnter` churn, and use `time.delta_secs()` rather than deprecated `delta_seconds()`.
- **Context7 verification:** Check `context7` before using unfamiliar Bevy `0.20.1` or `bevy_ecs_tilemap` `0.20.0` types.

## 3-Layer Isometric Tilemap Rendering

- Configure tilemaps with `TilemapType::Isometric(IsoCoordSystem::Diamond)`.
- Separate rendering cleanly into 3 explicit layers with distinct `z` offsets:
  1. **Ground / Terrain layer:** Base planet surface, elevation, and resource deposits.
  2. **Structures layer:** Belts, inserters, assemblers, mines, and rival buildings.
  3. **Overlays & Items layer:** Belt items, blueprint ghosts, selection highlights, and hover cursors.

## Read-Only Mirroring of `sim_core`

- `client_bevy` is strictly a **read-only mirror** of authoritative `SimWorld` state.
- UI, camera, and tilemap sync systems must never mutate `SimWorld` internals directly; player inputs must construct typed commands and submit them through `net_protocol` / `SimWorld::apply_command`.

## `dev-brp` Feature Gating

- Gate Bevy Remote Protocol support strictly behind `#[cfg(feature = "dev-brp")]`:
  - Enable `RemotePlugin::default()` (`bevy::remote::RemotePlugin`) and `BrpExtrasPlugin` (`bevy_brp_extras::BrpExtrasPlugin`) only when `dev-brp` is active.
  - Never expose BRP plugins or ports in default/release client builds.
