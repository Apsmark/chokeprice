// SPDX-License-Identifier: MPL-2.0
//! Deterministic BFS flood-fill connectivity for building networks.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::types::{Building, NetworkId, TilePos};

/// Partition occupied building tiles into 4-connected networks using deterministic BFS.
///
/// Each component's `NetworkId` is the lexicographically smallest `TilePos` in that component.
pub fn compute_networks(
    buildings: &BTreeMap<TilePos, Building>,
    width: u32,
    height: u32,
) -> BTreeMap<TilePos, NetworkId> {
    let mut assignments = BTreeMap::new();
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();

    for &start in buildings.keys() {
        if !visited.insert(start) {
            continue;
        }
        // Because `buildings` is a BTreeMap, `start` is guaranteed to be the
        // lexicographically smallest tile in its connected component.
        let net_id = NetworkId(start);
        queue.push_back(start);

        while let Some(pos) = queue.pop_front() {
            assignments.insert(pos, net_id);

            for neighbor in cardinal_neighbors(pos, width, height) {
                if buildings.contains_key(&neighbor) && visited.insert(neighbor) {
                    queue.push_back(neighbor);
                }
            }
        }
    }

    assignments
}

fn cardinal_neighbors(pos: TilePos, width: u32, height: u32) -> impl Iterator<Item = TilePos> {
    let left = pos.x.checked_sub(1).map(|x| TilePos::new(x, pos.y));
    let right = pos
        .x
        .checked_add(1)
        .filter(|&x| x < width)
        .map(|x| TilePos::new(x, pos.y));
    let down = pos.y.checked_sub(1).map(|y| TilePos::new(pos.x, y));
    let up = pos
        .y
        .checked_add(1)
        .filter(|&y| y < height)
        .map(|y| TilePos::new(pos.x, y));
    [left, right, down, up].into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{BuildingKind, PlayerId};

    #[test]
    fn disjoint_components_merge_when_bridged_by_conduit() {
        let mut buildings = BTreeMap::new();
        let p = PlayerId(1);
        buildings.insert(
            TilePos::new(2, 2),
            Building::new(BuildingKind::Extractor, p),
        );
        buildings.insert(TilePos::new(3, 2), Building::new(BuildingKind::Conduit, p));

        buildings.insert(
            TilePos::new(5, 2),
            Building::new(BuildingKind::Processor, p),
        );
        buildings.insert(
            TilePos::new(6, 2),
            Building::new(BuildingKind::ExportHub, p),
        );

        let before = compute_networks(&buildings, 16, 16);
        assert_eq!(
            before.get(&TilePos::new(2, 2)),
            Some(&NetworkId(TilePos::new(2, 2)))
        );
        assert_eq!(
            before.get(&TilePos::new(3, 2)),
            Some(&NetworkId(TilePos::new(2, 2)))
        );
        assert_eq!(
            before.get(&TilePos::new(5, 2)),
            Some(&NetworkId(TilePos::new(5, 2)))
        );
        assert_eq!(
            before.get(&TilePos::new(6, 2)),
            Some(&NetworkId(TilePos::new(5, 2)))
        );
        assert_ne!(
            before.get(&TilePos::new(2, 2)),
            before.get(&TilePos::new(5, 2))
        );

        // Bridge the gap at (4, 2) with a Conduit.
        buildings.insert(TilePos::new(4, 2), Building::new(BuildingKind::Conduit, p));
        let after = compute_networks(&buildings, 16, 16);
        let expected = NetworkId(TilePos::new(2, 2));
        for x in 2..=6 {
            assert_eq!(after.get(&TilePos::new(x, 2)), Some(&expected));
        }
    }

    #[test]
    fn untouched_component_keeps_stable_network_id() {
        let mut buildings = BTreeMap::new();
        let p = PlayerId(1);
        buildings.insert(
            TilePos::new(10, 10),
            Building::new(BuildingKind::Processor, p),
        );
        buildings.insert(
            TilePos::new(11, 10),
            Building::new(BuildingKind::ExportHub, p),
        );

        let first = compute_networks(&buildings, 16, 16);
        let id_a = first.get(&TilePos::new(10, 10)).copied();

        buildings.insert(TilePos::new(1, 1), Building::new(BuildingKind::Conduit, p));
        let second = compute_networks(&buildings, 16, 16);
        assert_eq!(second.get(&TilePos::new(10, 10)).copied(), id_a);
        assert_eq!(
            second.get(&TilePos::new(1, 1)),
            Some(&NetworkId(TilePos::new(1, 1)))
        );
    }
}
