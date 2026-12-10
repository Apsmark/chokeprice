// SPDX-License-Identifier: MPL-2.0
//! Three-layer isometric diamond tilemap setup and mouse-to-tile picking.

use bevy::math::Vec4Swizzles;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_ecs_tilemap::prelude::*;

use crate::atlas::{
    ATLAS_ASSET_PATH, TILE_GLYPH_CONDUIT, TILE_GLYPH_EXPORT_HUB, TILE_GLYPH_EXTRACTOR,
    TILE_GLYPH_PROCESSOR, TILE_HEIGHT_PX, TILE_HOVER_HIGHLIGHT, TILE_WIDTH_PX,
};
use crate::camera::MainCamera;
use crate::terrain::{MAP_HEIGHT, MAP_WIDTH, MarsTerrainMap};

/// Z depth for Layer 0: terrain diamond floor.
pub const LAYER_TERRAIN_Z: f32 = 0.0;
/// Z depth for Layer 1: upright ASCII building glyphs.
pub const LAYER_BUILDINGS_Z: f32 = 1.0;
/// Z depth for Layer 2: interactive hover highlight overlay.
pub const LAYER_OVERLAY_Z: f32 = 2.0;

/// Isometric diamond projection used across all 3 tilemap layers.
pub const MAP_TYPE: TilemapType = TilemapType::Isometric(IsoCoordSystem::Diamond);
/// Shared anchor centering the 64x64 diamond around world origin.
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

/// Currently hovered isometric tile coordinate, if the cursor lies inside the 64x64 map.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoveredTile(pub Option<TilePos>);

/// Tracks which tile currently holds a spawned highlight entity on `OverlayTilemap`.
#[derive(Resource, Default)]
struct ActiveHoverOverlay(Option<TilePos>);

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

/// Shared map dimensions (`64x64` tiles).
pub const fn map_size() -> TilemapSize {
    TilemapSize {
        x: MAP_WIDTH,
        y: MAP_HEIGHT,
    }
}

/// Compute the world-space center of an isometric tile using the shared map parameters.
pub fn tile_center_world(tile_pos: TilePos) -> Vec2 {
    tile_pos.center_in_world(
        &map_size(),
        &grid_size(),
        &tile_size(),
        &MAP_TYPE,
        &MAP_ANCHOR,
    )
}

/// Demo structures placed near `(32, 32)` for immediate visual inspection of ASCII glyph legibility.
const DEMO_STRUCTURES: [(u32, u32, u32); 4] = [
    (31, 32, TILE_GLYPH_EXTRACTOR),  // '#' Extractor on Iron Seam
    (32, 32, TILE_GLYPH_CONDUIT),    // '=' Conduit on Mars Regolith
    (33, 32, TILE_GLYPH_PROCESSOR),  // '^' Processor on Mars Regolith
    (34, 32, TILE_GLYPH_EXPORT_HUB), // '$' Export Hub on Mars Regolith
];

/// Plugin managing the 3 isometric tilemap layers and cursor tile picking.
pub struct IsometricMapPlugin;

impl Plugin for IsometricMapPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<TerrainLayer>()
            .register_type::<BuildingLayer>()
            .register_type::<OverlayLayer>()
            .insert_resource(MarsTerrainMap::generate_default())
            .init_resource::<HoveredTile>()
            .init_resource::<ActiveHoverOverlay>()
            .add_systems(Startup, spawn_tilemaps)
            .add_systems(
                Update,
                (update_hovered_tile, sync_hover_overlay)
                    .chain()
                    .after(crate::camera::camera_controls),
            );
    }
}

fn spawn_tilemaps(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    terrain: Res<MarsTerrainMap>,
) {
    let atlas_handle: Handle<Image> = asset_server.load(ATLAS_ASSET_PATH);
    let size = map_size();
    let tile_sz = tile_size();
    let grid_sz = grid_size();

    // Layer 0 (Z = 0.0): Terrain diamonds.
    let terrain_entity = commands.spawn_empty().id();
    let mut terrain_storage = TileStorage::empty(size);
    for y in 0..size.y {
        for x in 0..size.x {
            let pos = TilePos { x, y };
            let tex_idx = terrain
                .get(x, y)
                .map_or(0, crate::terrain::TerrainKind::tile_index);
            let tile_entity = commands
                .spawn(TileBundle {
                    position: pos,
                    texture_index: TileTextureIndex(tex_idx),
                    tilemap_id: TilemapId(terrain_entity),
                    ..Default::default()
                })
                .id();
            terrain_storage.set(&pos, tile_entity);
        }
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

    // Layer 1 (Z = 1.0): Building ASCII glyphs (4 demo structures near center).
    let building_entity = commands.spawn_empty().id();
    let mut building_storage = TileStorage::empty(size);
    for (x, y, glyph_idx) in DEMO_STRUCTURES {
        let pos = TilePos { x, y };
        let tile_entity = commands
            .spawn(TileBundle {
                position: pos,
                texture_index: TileTextureIndex(glyph_idx),
                tilemap_id: TilemapId(building_entity),
                ..Default::default()
            })
            .id();
        building_storage.set(&pos, tile_entity);
    }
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

    // Layer 2 (Z = 2.0): Interactive hover highlight overlay.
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
fn update_hovered_tile(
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

fn sync_hover_overlay(
    mut commands: Commands,
    hovered: Res<HoveredTile>,
    mut active: ResMut<ActiveHoverOverlay>,
    mut overlay_q: Query<(Entity, &mut TileStorage), With<OverlayLayer>>,
) {
    if active.0 == hovered.0 {
        return;
    }

    let Ok((overlay_entity, mut storage)) = overlay_q.single_mut() else {
        return;
    };

    if let Some(old_pos) = active.0
        && let Some(old_tile_entity) = storage.get(&old_pos)
    {
        commands.entity(old_tile_entity).despawn();
        storage.remove(&old_pos);
    }

    if let Some(new_pos) = hovered.0 {
        let tile_entity = commands
            .spawn(TileBundle {
                position: new_pos,
                texture_index: TileTextureIndex(TILE_HOVER_HIGHLIGHT),
                tilemap_id: TilemapId(overlay_entity),
                ..Default::default()
            })
            .id();
        storage.set(&new_pos, tile_entity);
    }

    active.0 = hovered.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isometric_diamond_picking_round_trips_every_tile() {
        let size = map_size();
        let grid = grid_size();
        let tile = tile_size();

        for y in 0..size.y {
            for x in 0..size.x {
                let pos = TilePos { x, y };
                let world = tile_center_world(pos);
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
