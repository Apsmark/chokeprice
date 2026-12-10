// SPDX-License-Identifier: MPL-2.0
//! Presentation-only deterministic 64x64 Mars terrain showcase map.
//!
//! This module generates visual demo terrain for Session 2 without touching
//! authoritative `sim_core` state.

use bevy::prelude::*;

use crate::atlas::{
    TILE_BASALT_RIDGE, TILE_GEOTHERMAL_VENT, TILE_IRON_SEAM, TILE_MARS_REGOLITH, TILE_SILICON_VEIN,
};

/// Width of the isometric Mars grid in tiles.
pub const MAP_WIDTH: u32 = 64;
/// Height of the isometric Mars grid in tiles.
pub const MAP_HEIGHT: u32 = 64;
/// Startup focus X tile coordinate.
pub const CENTER_TILE_X: u32 = 32;
/// Startup focus Y tile coordinate.
pub const CENTER_TILE_Y: u32 = 32;

/// Visual terrain type rendered on Layer 0 (`TerrainTilemap`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainKind {
    MarsRegolith,
    BasaltRidge,
    IronSeam,
    SiliconVein,
    GeothermalVent,
}

impl TerrainKind {
    /// Atlas tile index corresponding to this terrain type.
    pub const fn tile_index(self) -> u32 {
        match self {
            Self::MarsRegolith => TILE_MARS_REGOLITH,
            Self::BasaltRidge => TILE_BASALT_RIDGE,
            Self::IronSeam => TILE_IRON_SEAM,
            Self::SiliconVein => TILE_SILICON_VEIN,
            Self::GeothermalVent => TILE_GEOTHERMAL_VENT,
        }
    }

    /// Human-readable label displayed in the bottom-left HUD status bar.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::MarsRegolith => "Mars Regolith",
            Self::BasaltRidge => "Basalt Ridge",
            Self::IronSeam => "Iron Seam",
            Self::SiliconVein => "Silicon Vein",
            Self::GeothermalVent => "Geothermal Vent",
        }
    }
}

/// Read-only showcase terrain table backing the 64x64 Mars tilemap and HUD readout.
#[derive(Resource, Debug, Clone)]
pub struct MarsTerrainMap {
    width: u32,
    height: u32,
    tiles: Vec<TerrainKind>,
}

impl MarsTerrainMap {
    /// Generate a deterministic 64x64 Mars terrain map using pure integer hashing.
    pub fn generate_default() -> Self {
        let width = MAP_WIDTH;
        let height = MAP_HEIGHT;
        let mut tiles = Vec::with_capacity((width * height) as usize);

        for y in 0..height {
            for x in 0..width {
                tiles.push(classify_tile(x, y));
            }
        }

        let mut map = Self {
            width,
            height,
            tiles,
        };

        // Ensure the center showcase around (32, 32) clearly displays the demo
        // structures (# = ^ $) and nearby resource deposits on startup.
        map.seed_center_showcase();
        map
    }

    /// Look up terrain kind at `(x, y)`, returning `None` if out of bounds.
    pub fn get(&self, x: u32, y: u32) -> Option<TerrainKind> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.tiles.get((y * self.width + x) as usize).copied()
    }

    fn set(&mut self, x: u32, y: u32, kind: TerrainKind) {
        if x < self.width
            && y < self.height
            && let Some(slot) = self.tiles.get_mut((y * self.width + x) as usize)
        {
            *slot = kind;
        }
    }

    fn seed_center_showcase(&mut self) {
        // Clear a calm regolith pad around the 4 demo buildings.
        for y in 30..=34 {
            for x in 30..=35 {
                self.set(x, y, TerrainKind::MarsRegolith);
            }
        }

        // Iron seam deposit directly under the Extractor (`#`) at (31, 32).
        for (x, y) in [(30, 32), (31, 32), (31, 31), (30, 31)] {
            self.set(x, y, TerrainKind::IronSeam);
        }

        // Silicon vein cluster just north-west of center.
        for (x, y) in [(29, 34), (30, 35), (31, 35), (30, 36)] {
            self.set(x, y, TerrainKind::SiliconVein);
        }

        // Basalt ridge outcrop just south-east of center.
        for (x, y) in [(34, 29), (35, 29), (35, 30), (36, 30)] {
            self.set(x, y, TerrainKind::BasaltRidge);
        }

        // Geothermal vent landmark visible near the center pad.
        self.set(32, 29, TerrainKind::GeothermalVent);
    }
}

/// Deterministic integer bit-mixer (SplitMix64-inspired).
const fn hash_u64(x: u32, y: u32, seed: u64) -> u64 {
    let mut z = ((x as u64) << 32) ^ (y as u64) ^ seed;
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Coarse 2D cluster score in `0..256` from integer-only cell hashing.
fn cluster_score(x: u32, y: u32, cell_shift: u32, seed: u64) -> u64 {
    let cell = 1u32 << cell_shift;
    let cx = x >> cell_shift;
    let cy = y >> cell_shift;
    let fx = (x & (cell - 1)) as u64;
    let fy = (y & (cell - 1)) as u64;
    let span = cell as u64;

    let v00 = hash_u64(cx, cy, seed) & 0xFF;
    let v10 = hash_u64(cx + 1, cy, seed) & 0xFF;
    let v01 = hash_u64(cx, cy + 1, seed) & 0xFF;
    let v11 = hash_u64(cx + 1, cy + 1, seed) & 0xFF;

    let top = v00 * (span - fx) + v10 * fx;
    let bot = v01 * (span - fx) + v11 * fx;
    (top * (span - fy) + bot * fy) / (span * span)
}

fn classify_tile(x: u32, y: u32) -> TerrainKind {
    // Rare geothermal vents scattered sparsely across the crater basin.
    let vent_roll = hash_u64(x, y, 0xA11C_E001);
    if (vent_roll & 0xFF) == 0 {
        return TerrainKind::GeothermalVent;
    }

    let ridge = cluster_score(x, y, 2, 0xB45A_1701);
    let iron = cluster_score(x, y, 2, 0x1204_5EA1);
    let silicon = cluster_score(x, y, 2, 0x511C_0401);
    let detail = hash_u64(x, y, 0xD37A_1101) & 0x1F;

    if ridge + detail > 206 {
        TerrainKind::BasaltRidge
    } else if iron + (detail / 2) > 202 {
        TerrainKind::IronSeam
    } else if silicon + (detail / 2) > 205 {
        TerrainKind::SiliconVein
    } else {
        TerrainKind::MarsRegolith
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_generation_is_deterministic_and_bounds_checked() {
        let a = MarsTerrainMap::generate_default();
        let b = MarsTerrainMap::generate_default();
        assert_eq!(a.tiles, b.tiles);
        assert_eq!(a.tiles.len(), (MAP_WIDTH * MAP_HEIGHT) as usize);
        assert_eq!(a.get(31, 32), Some(TerrainKind::IronSeam));
        assert_eq!(a.get(32, 32), Some(TerrainKind::MarsRegolith));
        assert_eq!(a.get(MAP_WIDTH, 0), None);
        assert_eq!(a.get(0, MAP_HEIGHT), None);
    }
}
