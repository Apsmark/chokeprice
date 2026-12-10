// SPDX-License-Identifier: MPL-2.0
//! Three-layer isometric diamond tilemap mirroring `SimWorld` read-only state and mouse picking.

use std::collections::BTreeMap;

use bevy::math::Vec4Swizzles;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_ecs_tilemap::prelude::*;
use sim_core::{BuildingKind, Terrain, TilePos as SimTilePos};

use crate::atlas::{
    ATLAS_ASSET_PATH, TILE_BASALT_RIDGE, TILE_GLYPH_CONDUIT, TILE_GLYPH_EXPORT_HUB,
    TILE_GLYPH_EXTRACTOR, TILE_GLYPH_PROCESSOR, TILE_GLYPH_STALLED_ALERT, TILE_HEIGHT_PX,
    TILE_HOVER_HIGHLIGHT, TILE_INVALID_HIGHLIGHT, TILE_IRON_SEAM, TILE_MARS_REGOLITH,
    TILE_SILICON_VEIN, TILE_WIDTH_PX,
};
use crate::camera::MainCamera;
use crate::input::SelectedTool;
use crate::sim::LocalSimWorld;

/// Z depth for Layer 0: terrain diamond floor.
pub const LAYER_TERRAIN_Z: f32 = 0.0;
/// Z depth for Layer 1: upright ASCII building glyphs.
pub const LAYER_BUILDINGS_Z: f32 = 1.0;
/// Z depth for Layer 2: stalled `!` alerts and interactive hover highlight overlay.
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

/// Currently hovered isometric tile coordinate, if the cursor lies inside the map bounds.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoveredTile(pub Option<TilePos>);

/// Cached mirror of spawned tiles on Layer 1 (`BuildingTilemap`) keyed by `(x, y)`.
#[derive(Resource, Default)]
struct BuildingLayerMirror(BTreeMap<(u32, u32), u32>);

/// Cached mirror of spawned tiles on Layer 2 (`OverlayTilemap`) keyed by `(x, y)`.
#[derive(Resource, Default)]
struct OverlayLayerMirror(BTreeMap<(u32, u32), u32>);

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

/// Plugin managing the 3 read-only mirrored isometric tilemap layers and cursor picking.
pub struct IsometricMapPlugin;

impl Plugin for IsometricMapPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<TerrainLayer>()
            .register_type::<BuildingLayer>()
            .register_type::<OverlayLayer>()
            .init_resource::<HoveredTile>()
            .init_resource::<BuildingLayerMirror>()
            .init_resource::<OverlayLayerMirror>()
            .add_systems(Startup, spawn_tilemaps)
            .add_systems(
                Update,
                (update_hovered_tile, sync_building_layer, sync_overlay_layer)
                    .chain()
                    .after(crate::camera::camera_controls),
            );
    }
}

fn spawn_tilemaps(mut commands: Commands, asset_server: Res<AssetServer>, sim: Res<LocalSimWorld>) {
    let atlas_handle: Handle<Image> = asset_server.load(ATLAS_ASSET_PATH);
    let size = map_size_from_world(&sim);
    let tile_sz = tile_size();
    let grid_sz = grid_size();

    // Layer 0 (Z = 0.0): Terrain diamonds mirrored read-only from `SimWorld`.
    let terrain_entity = commands.spawn_empty().id();
    let mut terrain_storage = TileStorage::empty(size);
    for (sim_pos, terrain) in sim.world().terrain().iter() {
        let pos = TilePos {
            x: sim_pos.x,
            y: sim_pos.y,
        };
        let tile_entity = commands
            .spawn(TileBundle {
                position: pos,
                texture_index: TileTextureIndex(terrain_tile_index(terrain)),
                tilemap_id: TilemapId(terrain_entity),
                ..Default::default()
            })
            .id();
        terrain_storage.set(&pos, tile_entity);
    }
    commands.entity(terrain_entity).insert((
        Name::new("TerrainTilemap"),
        TerrainLayer,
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

    // Layer 2 (Z = 2.0): Stalled `!` alerts and interactive hover cursor overlay.
    let overlay_entity = commands.spawn_empty().id();
    let overlay_storage = TileStorage::empty(size);
    commands.entity(overlay_entity).insert((
        Name::new("OverlayTilemap"),
        OverlayLayer,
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
    mut layer_q: Query<(Entity, &mut TileStorage), With<BuildingLayer>>,
    mut tex_q: Query<&mut TileTextureIndex>,
) {
    if !sim.is_changed() {
        return;
    }

    let Ok((layer_entity, mut storage)) = layer_q.single_mut() else {
        return;
    };

    let mut desired = BTreeMap::new();
    for (&pos, building) in sim.world().buildings() {
        desired.insert((pos.x, pos.y), building_tile_index(building.kind));
    }

    diff_sync_tilemap_layer(
        &mut commands,
        layer_entity,
        &mut storage,
        &mut tex_q,
        &mut mirror.0,
        desired,
    );
}

fn sync_overlay_layer(
    mut commands: Commands,
    sim: Res<LocalSimWorld>,
    hovered: Res<HoveredTile>,
    selected: Res<SelectedTool>,
    mut mirror: ResMut<OverlayLayerMirror>,
    mut layer_q: Query<(Entity, &mut TileStorage), With<OverlayLayer>>,
    mut tex_q: Query<&mut TileTextureIndex>,
) {
    if !sim.is_changed() && !hovered.is_changed() && !selected.is_changed() {
        return;
    }

    let Ok((layer_entity, mut storage)) = layer_q.single_mut() else {
        return;
    };

    let mut desired = BTreeMap::new();

    // Flag every stalled building with the crisp `!` alert glyph on Layer 2.
    for (&pos, building) in sim.world().buildings() {
        if building.stall.is_some() {
            desired.insert((pos.x, pos.y), TILE_GLYPH_STALLED_ALERT);
        }
    }

    // Highlight the currently hovered tile (showing invalid feedback if placement would fail).
    if let Some(pos) = hovered.0 {
        let sim_pos = SimTilePos::new(pos.x, pos.y);
        let tile_idx = if can_preview_place(sim.world(), sim_pos, selected.0) {
            TILE_HOVER_HIGHLIGHT
        } else {
            TILE_INVALID_HIGHLIGHT
        };
        desired.insert((pos.x, pos.y), tile_idx);
    }

    diff_sync_tilemap_layer(
        &mut commands,
        layer_entity,
        &mut storage,
        &mut tex_q,
        &mut mirror.0,
        desired,
    );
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
    tex_q: &mut Query<&mut TileTextureIndex>,
    current: &mut BTreeMap<(u32, u32), u32>,
    desired: BTreeMap<(u32, u32), u32>,
) {
    if *current == desired {
        return;
    }

    // Remove tiles no longer present in `desired`.
    for &(x, y) in current.keys() {
        if !desired.contains_key(&(x, y)) {
            let pos = TilePos { x, y };
            if let Some(entity) = storage.checked_remove(&pos) {
                commands.entity(entity).despawn();
            }
        }
    }

    // Spawn newly added tiles or update changed texture indices in-place.
    for (&(x, y), &tex_idx) in &desired {
        let pos = TilePos { x, y };
        match current.get(&(x, y)) {
            Some(&prev_idx) if prev_idx == tex_idx => {}
            Some(_) => {
                if let Some(entity) = storage.checked_get(&pos)
                    && let Ok(mut existing_tex) = tex_q.get_mut(entity)
                {
                    existing_tex.0 = tex_idx;
                }
            }
            None => {
                let tile_entity = commands
                    .spawn(TileBundle {
                        position: pos,
                        texture_index: TileTextureIndex(tex_idx),
                        tilemap_id: TilemapId(tilemap_entity),
                        ..Default::default()
                    })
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
