// SPDX-License-Identifier: MPL-2.0
//! Three-layer isometric diamond tilemap mirroring `SimWorld` read-only state,
//! mouse picking, and Layer 2 co-op peer `@` cursors with floating `[Name]` tags.

use std::collections::BTreeMap;

use bevy::math::Vec4Swizzles;
use bevy::prelude::*;
use bevy::sprite::Text2dShadow;
use bevy::text::{FontSize, FontSource};
use bevy::window::PrimaryWindow;
use bevy_ecs_tilemap::prelude::*;
use net_protocol::peer_color_for_id;
use sim_core::{BuildingKind, PlayerId, Terrain, TilePos as SimTilePos};

use crate::atlas::{
    ATLAS_ASSET_PATH, TILE_BASALT_RIDGE, TILE_GLYPH_CONDUIT, TILE_GLYPH_EXPORT_HUB,
    TILE_GLYPH_EXTRACTOR, TILE_GLYPH_PEER_CURSOR, TILE_GLYPH_PROCESSOR, TILE_GLYPH_STALLED_ALERT,
    TILE_HEIGHT_PX, TILE_HOVER_HIGHLIGHT, TILE_INVALID_HIGHLIGHT, TILE_IRON_SEAM,
    TILE_MARS_REGOLITH, TILE_SILICON_VEIN, TILE_WIDTH_PX,
};
use crate::camera::MainCamera;
use crate::input::SelectedTool;
use crate::net::NetSessionState;
use crate::sim::LocalSimWorld;
use crate::state::{AppState, InGameEnterSet};

/// Z depth for Layer 0: terrain diamond floor.
pub const LAYER_TERRAIN_Z: f32 = 0.0;
/// Z depth for Layer 1: upright ASCII building glyphs.
pub const LAYER_BUILDINGS_Z: f32 = 1.0;
/// Z depth for Layer 2: stalled `!` alerts, peer `@` cursors, and hover highlight overlay.
pub const LAYER_OVERLAY_Z: f32 = 2.0;

/// Isometric diamond projection used across all 3 tilemap layers.
pub const MAP_TYPE: TilemapType = TilemapType::Isometric(IsoCoordSystem::Diamond);
/// Shared anchor centering the isometric diamond around world origin.
pub const MAP_ANCHOR: TilemapAnchor = TilemapAnchor::Center;

/// Marker component for Layer 0 (`TerrainTilemap`).
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct TerrainLayer;

/// Marker component for Layer 1 (`BuildingTilemap`).
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct BuildingLayer;

/// Marker component for Layer 2 (`OverlayTilemap`).
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub struct OverlayLayer;

/// Floating world-space `[Name]` tag rendered on Layer 2 above a remote peer's cursor.
#[derive(Component, Reflect, Debug)]
#[reflect(Component)]
pub struct PeerCursorLabel(pub u16);

/// Currently hovered isometric tile coordinate, if the cursor lies inside the map bounds.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoveredTile(pub Option<TilePos>);

/// Tracks the last `LocalSimWorld::snapshot_epoch` rendered into `TerrainTilemap`.
#[derive(Resource, Default)]
pub(crate) struct TerrainLayerEpoch(pub(crate) u64);

/// Cached mirror of spawned tiles on Layer 1 (`BuildingTilemap`) keyed by `(x, y)`.
#[derive(Resource, Default)]
pub(crate) struct BuildingLayerMirror(pub(crate) BTreeMap<(u32, u32), (u32, Color)>);

/// Cached mirror of spawned tiles on Layer 2 (`OverlayTilemap`) keyed by `(x, y)`.
#[derive(Resource, Default)]
pub(crate) struct OverlayLayerMirror(pub(crate) BTreeMap<(u32, u32), (u32, Color)>);

/// Active Layer 2 `Text2d` label entities keyed by `PlayerId`.
#[derive(Resource, Default)]
pub(crate) struct PeerLabelEntities(pub(crate) BTreeMap<PlayerId, Entity>);

/// Shared tile size (`64x32` px) matching `chokeprice_iso_atlas.png`.
pub const fn tile_size() -> TilemapTileSize {
    TilemapTileSize {
        x: TILE_WIDTH_PX,
        y: TILE_HEIGHT_PX,
    }
}

/// Shared grid spacing (`64x32` px) matching 2:1 isometric diamonds.
pub const fn grid_size() -> TilemapGridSize {
    TilemapGridSize {
        x: TILE_WIDTH_PX,
        y: TILE_HEIGHT_PX,
    }
}

/// Extract tilemap dimensions from the authoritative `LocalSimWorld`.
pub fn map_size_from_world(sim: &LocalSimWorld) -> TilemapSize {
    let terrain = sim.world().terrain();
    TilemapSize {
        x: terrain.width(),
        y: terrain.height(),
    }
}

/// Compute the world-space center of an isometric tile using the shared map parameters.
pub fn tile_center_world(tile_pos: TilePos, map_size: TilemapSize) -> Vec2 {
    tile_pos.center_in_world(
        &map_size,
        &grid_size(),
        &tile_size(),
        &MAP_TYPE,
        &MAP_ANCHOR,
    )
}

/// Map a `sim_core::Terrain` variant to its atlas tile index.
pub const fn terrain_tile_index(terrain: Terrain) -> u32 {
    match terrain {
        Terrain::MarsRegolith => TILE_MARS_REGOLITH,
        Terrain::BasaltRidge => TILE_BASALT_RIDGE,
        Terrain::IronSeam => TILE_IRON_SEAM,
        Terrain::SiliconVein => TILE_SILICON_VEIN,
    }
}

/// Map a `sim_core::BuildingKind` variant to its ASCII glyph atlas index.
pub const fn building_tile_index(kind: BuildingKind) -> u32 {
    match kind {
        BuildingKind::Extractor => TILE_GLYPH_EXTRACTOR,
        BuildingKind::Conduit => TILE_GLYPH_CONDUIT,
        BuildingKind::Processor => TILE_GLYPH_PROCESSOR,
        BuildingKind::ExportHub => TILE_GLYPH_EXPORT_HUB,
    }
}

/// Plugin managing the 3 read-only mirrored isometric tilemap layers, peer cursors, and picking.
pub struct IsometricMapPlugin;

impl Plugin for IsometricMapPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<TerrainLayer>()
            .register_type::<BuildingLayer>()
            .register_type::<OverlayLayer>()
            .register_type::<PeerCursorLabel>()
            .init_resource::<HoveredTile>()
            .init_resource::<TerrainLayerEpoch>()
            .init_resource::<BuildingLayerMirror>()
            .init_resource::<OverlayLayerMirror>()
            .init_resource::<PeerLabelEntities>()
            .add_systems(
                OnEnter(AppState::InGame),
                spawn_tilemaps.in_set(InGameEnterSet::SpawnView),
            )
            .add_systems(
                Update,
                (
                    sync_terrain_on_snapshot,
                    update_hovered_tile,
                    sync_building_layer,
                    sync_overlay_layer,
                    sync_peer_cursor_labels,
                )
                    .chain()
                    .after(crate::camera::camera_controls)
                    .run_if(in_state(AppState::InGame)),
            )
            .add_systems(OnExit(AppState::InGame), cleanup_map_on_exit);
    }
}

fn spawn_terrain_tiles(
    commands: &mut Commands,
    terrain_entity: Entity,
    sim: &LocalSimWorld,
    size: TilemapSize,
) -> TileStorage {
    let mut storage = TileStorage::empty(size);
    for (sim_pos, terrain) in sim.world().terrain().iter() {
        let pos = TilePos {
            x: sim_pos.x,
            y: sim_pos.y,
        };
        let tile_entity = commands
            .spawn((
                DespawnOnExit(AppState::InGame),
                TileBundle {
                    position: pos,
                    texture_index: TileTextureIndex(terrain_tile_index(terrain)),
                    tilemap_id: TilemapId(terrain_entity),
                    ..Default::default()
                },
            ))
            .id();
        storage.set(&pos, tile_entity);
    }
    storage
}

fn spawn_tilemaps(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    sim: Res<LocalSimWorld>,
    mut epoch: ResMut<TerrainLayerEpoch>,
) {
    let atlas_handle: Handle<Image> = asset_server.load(ATLAS_ASSET_PATH);
    let size = map_size_from_world(&sim);
    let tile_sz = tile_size();
    let grid_sz = grid_size();
    epoch.0 = sim.snapshot_epoch();

    // Layer 0 (Z = 0.0): Terrain diamonds mirrored read-only from `SimWorld`.
    let terrain_entity = commands.spawn_empty().id();
    let terrain_storage = spawn_terrain_tiles(&mut commands, terrain_entity, &sim, size);
    commands.entity(terrain_entity).insert((
        Name::new("TerrainTilemap"),
        TerrainLayer,
        DespawnOnExit(AppState::InGame),
        TilemapBundle {
            grid_size: grid_sz,
            map_type: MAP_TYPE,
            size,
            storage: terrain_storage,
            texture: TilemapTexture::Single(atlas_handle.clone()),
            tile_size: tile_sz,
            anchor: MAP_ANCHOR,
            transform: Transform::from_xyz(0.0, 0.0, LAYER_TERRAIN_Z),
            ..Default::default()
        },
    ));

    // Layer 1 (Z = 1.0): Building ASCII glyphs (populated dynamically by `sync_building_layer`).
    let building_entity = commands.spawn_empty().id();
    let building_storage = TileStorage::empty(size);
    commands.entity(building_entity).insert((
        Name::new("BuildingTilemap"),
        BuildingLayer,
        DespawnOnExit(AppState::InGame),
        TilemapBundle {
            grid_size: grid_sz,
            map_type: MAP_TYPE,
            size,
            storage: building_storage,
            texture: TilemapTexture::Single(atlas_handle.clone()),
            tile_size: tile_sz,
            anchor: MAP_ANCHOR,
            transform: Transform::from_xyz(0.0, 0.0, LAYER_BUILDINGS_Z),
            ..Default::default()
        },
    ));

    // Layer 2 (Z = 2.0): Stalled `!` alerts, peer `@` cursors, and interactive hover overlay.
    let overlay_entity = commands.spawn_empty().id();
    let overlay_storage = TileStorage::empty(size);
    commands.entity(overlay_entity).insert((
        Name::new("OverlayTilemap"),
        OverlayLayer,
        DespawnOnExit(AppState::InGame),
        TilemapBundle {
            grid_size: grid_sz,
            map_type: MAP_TYPE,
            size,
            storage: overlay_storage,
            texture: TilemapTexture::Single(atlas_handle),
            tile_size: tile_sz,
            anchor: MAP_ANCHOR,
            transform: Transform::from_xyz(0.0, 0.0, LAYER_OVERLAY_Z),
            ..Default::default()
        },
    ));
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn cleanup_map_on_exit(
    mut commands: Commands,
    mut layer_q: Query<
        (Entity, &mut TileStorage),
        Or<(With<TerrainLayer>, With<BuildingLayer>, With<OverlayLayer>)>,
    >,
    mut epoch: ResMut<TerrainLayerEpoch>,
    mut building_mirror: ResMut<BuildingLayerMirror>,
    mut overlay_mirror: ResMut<OverlayLayerMirror>,
    mut label_entities: ResMut<PeerLabelEntities>,
    mut hovered: ResMut<HoveredTile>,
) {
    for (layer_entity, mut storage) in &mut layer_q {
        for tile_entity in storage.drain() {
            commands.entity(tile_entity).try_despawn();
        }
        commands.entity(layer_entity).try_despawn();
    }
    for (_, entity) in core::mem::take(&mut label_entities.0) {
        commands.entity(entity).try_despawn();
    }
    epoch.0 = 0;
    building_mirror.0.clear();
    overlay_mirror.0.clear();
    hovered.0 = None;
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn sync_terrain_on_snapshot(
    mut commands: Commands,
    sim: Res<LocalSimWorld>,
    mut epoch: ResMut<TerrainLayerEpoch>,
    mut building_mirror: ResMut<BuildingLayerMirror>,
    mut overlay_mirror: ResMut<OverlayLayerMirror>,
    mut terrain_q: Query<
        (Entity, &mut TileStorage, &mut TilemapSize),
        (
            With<TerrainLayer>,
            Without<BuildingLayer>,
            Without<OverlayLayer>,
        ),
    >,
    mut building_q: Query<
        (&mut TileStorage, &mut TilemapSize),
        (
            With<BuildingLayer>,
            Without<TerrainLayer>,
            Without<OverlayLayer>,
        ),
    >,
    mut overlay_q: Query<
        (&mut TileStorage, &mut TilemapSize),
        (
            With<OverlayLayer>,
            Without<TerrainLayer>,
            Without<BuildingLayer>,
        ),
    >,
) {
    if sim.snapshot_epoch() == epoch.0 {
        return;
    }
    epoch.0 = sim.snapshot_epoch();

    let new_size = map_size_from_world(&sim);

    if let Ok((terrain_entity, mut storage, mut size)) = terrain_q.single_mut() {
        for entity in storage.drain() {
            commands.entity(entity).try_despawn();
        }
        *storage = spawn_terrain_tiles(&mut commands, terrain_entity, &sim, new_size);
        *size = new_size;
    }

    if let Ok((mut storage, mut size)) = building_q.single_mut()
        && *size != new_size
    {
        for entity in storage.drain() {
            commands.entity(entity).try_despawn();
        }
        *storage = TileStorage::empty(new_size);
        *size = new_size;
        building_mirror.0.clear();
    }

    if let Ok((mut storage, mut size)) = overlay_q.single_mut()
        && *size != new_size
    {
        for entity in storage.drain() {
            commands.entity(entity).try_despawn();
        }
        *storage = TileStorage::empty(new_size);
        *size = new_size;
        overlay_mirror.0.clear();
    }
}

#[allow(clippy::type_complexity)]
pub fn update_hovered_tile(
    window_q: Query<&Window, With<PrimaryWindow>>,
    camera_q: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    terrain_map_q: Query<
        (
            &TilemapSize,
            &TilemapGridSize,
            &TilemapTileSize,
            &TilemapType,
            &TilemapAnchor,
            &GlobalTransform,
        ),
        With<TerrainLayer>,
    >,
    mut hovered: ResMut<HoveredTile>,
) {
    let next_tile = (|| {
        let window = window_q.single().ok()?;
        let cursor_viewport = window.cursor_position()?;
        let (camera, camera_transform) = camera_q.single().ok()?;
        let world_pos = camera
            .viewport_to_world_2d(camera_transform, cursor_viewport)
            .ok()?;

        let (size, grid_sz, tile_sz, map_type, anchor, map_transform) =
            terrain_map_q.single().ok()?;
        let cursor_in_map =
            (map_transform.to_matrix().inverse() * Vec4::from((world_pos, 0.0, 1.0))).xy();

        TilePos::from_world_pos(&cursor_in_map, size, grid_sz, tile_sz, map_type, anchor)
    })();

    if hovered.0 != next_tile {
        hovered.0 = next_tile;
    }
}

fn sync_building_layer(
    mut commands: Commands,
    sim: Res<LocalSimWorld>,
    mut mirror: ResMut<BuildingLayerMirror>,
    mut layer_q: Query<(Entity, Ref<BuildingLayer>, &mut TileStorage)>,
    mut tile_q: Query<(&mut TileTextureIndex, &mut TileColor)>,
) {
    let Ok((layer_entity, layer_meta, mut storage)) = layer_q.single_mut() else {
        return;
    };
    if !sim.is_changed() && !layer_meta.is_added() {
        return;
    }

    let mut desired = BTreeMap::new();
    for (&pos, building) in sim.world().buildings() {
        desired.insert(
            (pos.x, pos.y),
            (building_tile_index(building.kind), Color::WHITE),
        );
    }

    diff_sync_tilemap_layer(
        &mut commands,
        layer_entity,
        &mut storage,
        &mut tile_q,
        &mut mirror.0,
        desired,
    );
}

#[allow(clippy::too_many_arguments)]
fn sync_overlay_layer(
    mut commands: Commands,
    sim: Res<LocalSimWorld>,
    hovered: Res<HoveredTile>,
    selected: Res<SelectedTool>,
    session: Option<Res<NetSessionState>>,
    mut mirror: ResMut<OverlayLayerMirror>,
    mut layer_q: Query<(Entity, Ref<OverlayLayer>, &mut TileStorage)>,
    mut tile_q: Query<(&mut TileTextureIndex, &mut TileColor)>,
) {
    let Ok((layer_entity, layer_meta, mut storage)) = layer_q.single_mut() else {
        return;
    };

    let session_changed = session.as_ref().is_some_and(|s| s.is_changed());
    if !sim.is_changed()
        && !hovered.is_changed()
        && !selected.is_changed()
        && !session_changed
        && !layer_meta.is_added()
    {
        return;
    }

    let mut desired = BTreeMap::new();

    // 1. Flag every stalled building with the crisp `!` alert glyph on Layer 2.
    for (&pos, building) in sim.world().buildings() {
        if building.stall.is_some() {
            desired.insert((pos.x, pos.y), (TILE_GLYPH_STALLED_ALERT, Color::WHITE));
        }
    }

    // 2. Render each remote peer's `@` cursor on Layer 2 tinted in their palette color.
    let terrain = sim.world().terrain();
    if let Some(session) = session.as_deref() {
        for (&player_id, &peer_pos) in &session.peer_cursors {
            if Some(player_id) == session.local_player_id {
                continue;
            }
            if peer_pos.x >= terrain.width() || peer_pos.y >= terrain.height() {
                continue;
            }
            let rgb = session
                .peers
                .iter()
                .find(|p| p.player_id == player_id)
                .map_or_else(|| peer_color_for_id(player_id), |p| p.color_rgb);
            desired.insert(
                (peer_pos.x, peer_pos.y),
                (
                    TILE_GLYPH_PEER_CURSOR,
                    Color::srgb_u8(rgb[0], rgb[1], rgb[2]),
                ),
            );
        }
    }

    // 3. Highlight the locally hovered tile (showing invalid feedback if placement would fail).
    if let Some(pos) = hovered.0 {
        let sim_pos = SimTilePos::new(pos.x, pos.y);
        let tile_idx = if can_preview_place(sim.world(), sim_pos, selected.0) {
            TILE_HOVER_HIGHLIGHT
        } else {
            TILE_INVALID_HIGHLIGHT
        };
        desired.insert((pos.x, pos.y), (tile_idx, Color::WHITE));
    }

    diff_sync_tilemap_layer(
        &mut commands,
        layer_entity,
        &mut storage,
        &mut tile_q,
        &mut mirror.0,
        desired,
    );
}

#[allow(clippy::type_complexity)]
fn sync_peer_cursor_labels(
    mut commands: Commands,
    sim: Res<LocalSimWorld>,
    session: Option<Res<NetSessionState>>,
    overlay_added: Query<(), Added<OverlayLayer>>,
    mut label_entities: ResMut<PeerLabelEntities>,
    mut label_q: Query<(&mut Text2d, &mut TextColor, &mut Transform), With<PeerCursorLabel>>,
) {
    let Some(session) = session else {
        return;
    };
    if !session.is_changed() && !sim.is_changed() && overlay_added.is_empty() {
        return;
    }

    let size = map_size_from_world(&sim);
    let mut desired: BTreeMap<PlayerId, (String, Color, Vec3)> = BTreeMap::new();

    for (&player_id, &peer_pos) in &session.peer_cursors {
        if Some(player_id) == session.local_player_id {
            continue;
        }
        if peer_pos.x >= size.x || peer_pos.y >= size.y {
            continue;
        }
        let (name, rgb) = session
            .peers
            .iter()
            .find(|p| p.player_id == player_id)
            .map_or_else(
                || (format!("P{}", player_id.0), peer_color_for_id(player_id)),
                |p| (p.name.clone(), p.color_rgb),
            );
        let world_xy = tile_center_world(
            TilePos {
                x: peer_pos.x,
                y: peer_pos.y,
            },
            size,
        );
        let label_pos = Vec3::new(
            world_xy.x,
            world_xy.y + TILE_HEIGHT_PX * 0.72,
            LAYER_OVERLAY_Z + 0.2,
        );
        desired.insert(
            player_id,
            (
                format!("[{name}]"),
                Color::srgb_u8(rgb[0], rgb[1], rgb[2]),
                label_pos,
            ),
        );
    }

    let stale: Vec<PlayerId> = label_entities
        .0
        .keys()
        .copied()
        .filter(|id| !desired.contains_key(id))
        .collect();
    for id in stale {
        if let Some(entity) = label_entities.0.remove(&id) {
            commands.entity(entity).try_despawn();
        }
    }

    for (player_id, (text, color, pos)) in desired {
        if let Some(&entity) = label_entities.0.get(&player_id)
            && let Ok((mut text_comp, mut color_comp, mut transform)) = label_q.get_mut(entity)
        {
            if text_comp.0 != text {
                text_comp.0 = text;
            }
            color_comp.0 = color;
            transform.translation = pos;
        } else {
            let entity = commands
                .spawn((
                    Name::new(format!("PeerCursorLabel_{}", player_id.0)),
                    PeerCursorLabel(player_id.0),
                    DespawnOnExit(AppState::InGame),
                    Text2d::new(text),
                    TextFont {
                        font: FontSource::default(),
                        font_size: FontSize::Px(13.0),
                        ..default()
                    },
                    TextColor(color),
                    Text2dShadow {
                        offset: Vec2::new(1.5, -1.5),
                        color: Color::srgba(0.03, 0.02, 0.03, 0.95),
                    },
                    Transform::from_translation(pos),
                ))
                .id();
            label_entities.0.insert(player_id, entity);
        }
    }
}

fn can_preview_place(world: &sim_core::SimWorld, pos: SimTilePos, kind: BuildingKind) -> bool {
    let Some(terrain) = world.terrain().get(pos) else {
        return false;
    };
    if !terrain.is_buildable() || world.building_at(pos).is_some() {
        return false;
    }
    if kind == BuildingKind::Extractor && terrain.resource_kind().is_none() {
        return false;
    }
    true
}

fn diff_sync_tilemap_layer(
    commands: &mut Commands,
    tilemap_entity: Entity,
    storage: &mut TileStorage,
    tile_q: &mut Query<(&mut TileTextureIndex, &mut TileColor)>,
    current: &mut BTreeMap<(u32, u32), (u32, Color)>,
    desired: BTreeMap<(u32, u32), (u32, Color)>,
) {
    if *current == desired {
        return;
    }

    // Remove tiles no longer present in `desired`.
    for &(x, y) in current.keys() {
        if !desired.contains_key(&(x, y)) {
            let pos = TilePos { x, y };
            if let Some(entity) = storage.checked_remove(&pos) {
                commands.entity(entity).try_despawn();
            }
        }
    }

    // Spawn newly added tiles or update changed texture indices / colors in-place.
    for (&(x, y), &(tex_idx, color)) in &desired {
        let pos = TilePos { x, y };
        match current.get(&(x, y)) {
            Some(&(prev_idx, prev_color)) if prev_idx == tex_idx && prev_color == color => {}
            Some(_) => {
                if let Some(entity) = storage.checked_get(&pos)
                    && let Ok((mut existing_tex, mut existing_color)) = tile_q.get_mut(entity)
                {
                    existing_tex.0 = tex_idx;
                    existing_color.0 = color;
                }
            }
            None => {
                let tile_entity = commands
                    .spawn((
                        DespawnOnExit(AppState::InGame),
                        TileBundle {
                            position: pos,
                            texture_index: TileTextureIndex(tex_idx),
                            color: TileColor(color),
                            tilemap_id: TilemapId(tilemap_entity),
                            ..Default::default()
                        },
                    ))
                    .id();
                storage.set(&pos, tile_entity);
            }
        }
    }

    *current = desired;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isometric_diamond_picking_round_trips_every_tile() {
        let size = TilemapSize { x: 64, y: 64 };
        let grid = grid_size();
        let tile = tile_size();

        for y in 0..size.y {
            for x in 0..size.x {
                let pos = TilePos { x, y };
                let world = tile_center_world(pos, size);
                let picked =
                    TilePos::from_world_pos(&world, &size, &grid, &tile, &MAP_TYPE, &MAP_ANCHOR);
                assert_eq!(picked, Some(pos), "round-trip failed for ({x}, {y})");
            }
        }

        // Far outside the 64x64 diamond must return None.
        let off_map = Vec2::new(10_000.0, 10_000.0);
        assert_eq!(
            TilePos::from_world_pos(&off_map, &size, &grid, &tile, &MAP_TYPE, &MAP_ANCHOR),
            None
        );
    }
}
