// SPDX-License-Identifier: MPL-2.0
//! Deterministic `ChaCha8Rng` planet terrain generator.

use rand_chacha::ChaCha8Rng;
use rand_chacha::rand_core::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};

use crate::profile::PlanetProfile;
use crate::types::{MILLI_UNIT, Terrain, TilePos};

/// Row-major grid of deterministic planet surface terrain tiles.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerrainGrid {
    width: u32,
    height: u32,
    tiles: Vec<Terrain>,
}

impl TerrainGrid {
    /// Construct a uniform terrain grid of the given dimensions.
    pub fn filled(width: u32, height: u32, fill: Terrain) -> Self {
        let len = (width as usize).saturating_mul(height as usize);
        Self {
            width,
            height,
            tiles: vec![fill; len],
        }
    }

    /// Generate deterministic clustered planet terrain using `ChaCha8Rng`.
    pub fn generate(profile: &PlanetProfile) -> Self {
        let mut grid = Self::filled(profile.width, profile.height, Terrain::MarsRegolith);
        if profile.width == 0 || profile.height == 0 {
            return grid;
        }

        let mut rng = ChaCha8Rng::seed_from_u64(profile.seed);
        let area = i64::from(profile.width).saturating_mul(i64::from(profile.height));

        // 1. Basalt ridges (unbuildable volcanic obstacles as meandering ridges).
        let ridge_count = ((area / 450).clamp(1, 24)) as u32;
        for _ in 0..ridge_count {
            carve_basalt_ridge(&mut grid, &mut rng);
        }

        // 2. Clustered Iron Seams scaled by iron_density_milli.
        let iron_clusters = scaled_cluster_count(area, profile.iron_density_milli);
        for _ in 0..iron_clusters {
            grow_resource_cluster(&mut grid, &mut rng, Terrain::IronSeam, 6, 14);
        }

        // 3. Clustered Silicon Veins scaled by silicon_density_milli.
        let silicon_clusters = scaled_cluster_count(area, profile.silicon_density_milli);
        for _ in 0..silicon_clusters {
            grow_resource_cluster(&mut grid, &mut rng, Terrain::SiliconVein, 5, 12);
        }

        grid
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub const fn len(&self) -> usize {
        self.tiles.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Look up the terrain at `pos`, returning `None` if out of bounds.
    pub fn get(&self, pos: TilePos) -> Option<Terrain> {
        if pos.x >= self.width || pos.y >= self.height {
            return None;
        }
        let idx = (pos.y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(pos.x as usize)?;
        self.tiles.get(idx).copied()
    }

    /// Mutate a tile if `pos` is in bounds.
    pub(crate) fn set(&mut self, pos: TilePos, terrain: Terrain) {
        if pos.x < self.width
            && pos.y < self.height
            && let Some(idx) = (pos.y as usize)
                .checked_mul(self.width as usize)
                .and_then(|row| row.checked_add(pos.x as usize))
            && let Some(slot) = self.tiles.get_mut(idx)
        {
            *slot = terrain;
        }
    }

    /// Iterate all `(TilePos, Terrain)` entries in deterministic row-major order.
    pub fn iter(&self) -> impl Iterator<Item = (TilePos, Terrain)> + '_ {
        self.tiles.iter().enumerate().map(|(idx, &terrain)| {
            let x = (idx % self.width as usize) as u32;
            let y = (idx / self.width as usize) as u32;
            (TilePos { x, y }, terrain)
        })
    }
}

/// Unbiased bounded integer sample in `0..upper` using rejection sampling.
fn next_bounded(rng: &mut ChaCha8Rng, upper: u32) -> u32 {
    if upper <= 1 {
        return 0;
    }
    let threshold = upper.wrapping_neg() % upper;
    loop {
        let sample = rng.next_u32();
        if sample >= threshold {
            return sample % upper;
        }
    }
}

fn next_range_inclusive(rng: &mut ChaCha8Rng, low: u32, high: u32) -> u32 {
    if high <= low {
        return low;
    }
    low + next_bounded(rng, high - low + 1)
}

fn scaled_cluster_count(area: i64, density_milli: i64) -> u32 {
    if density_milli <= 0 || area <= 0 {
        return 0;
    }
    let numerator = i128::from(area).saturating_mul(i128::from(density_milli));
    let denominator = 320i128 * i128::from(MILLI_UNIT);
    (numerator / denominator).clamp(1, 64) as u32
}

const CARDINAL_DELTAS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn step_in_bounds(pos: TilePos, dir_idx: usize, width: u32, height: u32) -> Option<TilePos> {
    let (dx, dy) = CARDINAL_DELTAS[dir_idx % 4];
    let nx = pos.x as i64 + i64::from(dx);
    let ny = pos.y as i64 + i64::from(dy);
    if nx >= 0 && ny >= 0 && nx < i64::from(width) && ny < i64::from(height) {
        Some(TilePos::new(nx as u32, ny as u32))
    } else {
        None
    }
}

fn in_center_safe_zone(pos: TilePos, width: u32, height: u32) -> bool {
    if width < 12 || height < 12 {
        return false;
    }
    let cx = width / 2;
    let cy = height / 2;
    pos.x.abs_diff(cx) <= 2 && pos.y.abs_diff(cy) <= 2
}

fn carve_basalt_ridge(grid: &mut TerrainGrid, rng: &mut ChaCha8Rng) {
    let width = grid.width();
    let height = grid.height();
    let mut pos = TilePos::new(next_bounded(rng, width), next_bounded(rng, height));
    if in_center_safe_zone(pos, width, height) {
        return;
    }

    let length = next_range_inclusive(rng, 8, 18);
    let mut heading = next_bounded(rng, 4) as usize;

    for _ in 0..length {
        if !in_center_safe_zone(pos, width, height) {
            grid.set(pos, Terrain::BasaltRidge);
            // Occasionally widen the ridge by 1 orthogonal tile for rocky outcrops.
            if next_bounded(rng, 3) == 0 {
                let side_dir = (heading + 2) % 4;
                if let Some(side) = step_in_bounds(pos, side_dir, width, height)
                    && !in_center_safe_zone(side, width, height)
                {
                    grid.set(side, Terrain::BasaltRidge);
                }
            }
        }

        // Maintain heading ~60% of steps, meander otherwise.
        if next_bounded(rng, 5) >= 3 {
            heading = next_bounded(rng, 4) as usize;
        }
        if let Some(next_pos) = step_in_bounds(pos, heading, width, height) {
            pos = next_pos;
        } else {
            heading = (heading + 1) % 4;
        }
    }
}

fn grow_resource_cluster(
    grid: &mut TerrainGrid,
    rng: &mut ChaCha8Rng,
    terrain: Terrain,
    min_tiles: u32,
    max_tiles: u32,
) {
    let width = grid.width();
    let height = grid.height();
    let target = next_range_inclusive(rng, min_tiles, max_tiles) as usize;

    // Pick a regolith seed tile (up to 16 retries).
    let mut seed = None;
    for _ in 0..16 {
        let candidate = TilePos::new(next_bounded(rng, width), next_bounded(rng, height));
        if grid.get(candidate) == Some(Terrain::MarsRegolith) {
            seed = Some(candidate);
            break;
        }
    }
    let Some(start) = seed else {
        return;
    };

    grid.set(start, terrain);
    let mut members = Vec::with_capacity(target);
    members.push(start);

    // Grow an organic connected blob from existing cluster tiles.
    let max_attempts = target.saturating_mul(6);
    for _ in 0..max_attempts {
        if members.len() >= target {
            break;
        }
        let anchor_idx = next_bounded(rng, members.len() as u32) as usize;
        let dir = next_bounded(rng, 4) as usize;
        let Some(anchor) = members.get(anchor_idx).copied() else {
            break;
        };
        if let Some(next_pos) = step_in_bounds(anchor, dir, width, height)
            && grid.get(next_pos) == Some(Terrain::MarsRegolith)
        {
            grid.set(next_pos, terrain);
            members.push(next_pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARS_PROTOTYPE_RON: &str = include_str!("../../../assets/planets/mars_prototype.ron");

    fn mars_profile() -> PlanetProfile {
        PlanetProfile::from_ron_str(MARS_PROTOTYPE_RON).expect("valid mars profile")
    }

    #[test]
    fn same_seed_produces_bit_identical_terrain() {
        let profile = mars_profile();
        let grid_a = TerrainGrid::generate(&profile);
        let grid_b = TerrainGrid::generate(&profile);
        assert_eq!(grid_a, grid_b);
        assert_eq!(grid_a.len(), (profile.width * profile.height) as usize);
    }

    #[test]
    fn different_seed_produces_distinct_terrain() {
        let profile_a = mars_profile();
        let mut profile_b = profile_a.clone();
        profile_b.seed = profile_a.seed.wrapping_add(1);
        let grid_a = TerrainGrid::generate(&profile_a);
        let grid_b = TerrainGrid::generate(&profile_b);
        assert_ne!(grid_a, grid_b);
    }

    #[test]
    fn mars_prototype_generates_all_four_clustered_terrain_types() {
        let profile = mars_profile();
        let grid = TerrainGrid::generate(&profile);

        let mut regolith = 0u32;
        let mut iron = 0u32;
        let mut silicon = 0u32;
        let mut basalt = 0u32;
        let mut iron_clustered = 0u32;
        let mut silicon_clustered = 0u32;

        for (pos, terrain) in grid.iter() {
            match terrain {
                Terrain::MarsRegolith => regolith += 1,
                Terrain::IronSeam => {
                    iron += 1;
                    if has_same_neighbor(&grid, pos, Terrain::IronSeam) {
                        iron_clustered += 1;
                    }
                }
                Terrain::SiliconVein => {
                    silicon += 1;
                    if has_same_neighbor(&grid, pos, Terrain::SiliconVein) {
                        silicon_clustered += 1;
                    }
                }
                Terrain::BasaltRidge => basalt += 1,
            }
        }

        assert!(regolith > 2_000, "expected mostly regolith, got {regolith}");
        assert!(iron >= 20, "expected iron seams, got {iron}");
        assert!(silicon >= 15, "expected silicon veins, got {silicon}");
        assert!(basalt >= 20, "expected basalt ridges, got {basalt}");
        assert!(
            iron_clustered * 2 >= iron,
            "iron seams should be clustered ({iron_clustered}/{iron})"
        );
        assert!(
            silicon_clustered * 2 >= silicon,
            "silicon veins should be clustered ({silicon_clustered}/{silicon})"
        );
    }

    fn has_same_neighbor(grid: &TerrainGrid, pos: TilePos, kind: Terrain) -> bool {
        let neighbors = [
            pos.x.checked_sub(1).map(|x| TilePos::new(x, pos.y)),
            pos.x.checked_add(1).map(|x| TilePos::new(x, pos.y)),
            pos.y.checked_sub(1).map(|y| TilePos::new(pos.x, y)),
            pos.y.checked_add(1).map(|y| TilePos::new(pos.x, y)),
        ];
        neighbors
            .into_iter()
            .flatten()
            .any(|n| grid.get(n) == Some(kind))
    }
}
