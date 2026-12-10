// SPDX-License-Identifier: MPL-2.0
//! Authoritative shared-company simulation world, economy stepping, and canonical hashing.

use core::fmt;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::command::{CommandError, PlayerCommand, SimEvent};
use crate::economy::{RulesetConfig, RulesetError};
use crate::mapgen::TerrainGrid;
use crate::network::compute_networks;
use crate::profile::{PlanetProfile, ProfileError};
use crate::types::{
    Building, BuildingKind, MILLI_UNIT, NetworkId, PlayerId, ResourceKind, StallReason,
    TICKS_PER_SECOND, Terrain, Tick, TilePos,
};

/// Shared company treasury tracking credits, cumulative totals, and 1-second rolling revenue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyTreasury {
    pub credits_milli: i64,
    pub lifetime_revenue_milli: i64,
    pub lifetime_spent_milli: i64,
    pub lifetime_alloy_exported_milli: i64,
    pub credits_per_sec_milli: i64,
    income_ring: [i64; TICKS_PER_SECOND as usize],
    ring_cursor: usize,
}

impl CompanyTreasury {
    /// Initialize a treasury with the planet's starting capital.
    pub const fn new(starting_credits_milli: i64) -> Self {
        Self {
            credits_milli: starting_credits_milli,
            lifetime_revenue_milli: 0,
            lifetime_spent_milli: 0,
            lifetime_alloy_exported_milli: 0,
            credits_per_sec_milli: 0,
            income_ring: [0; TICKS_PER_SECOND as usize],
            ring_cursor: 0,
        }
    }

    fn spend(&mut self, cost_milli: i64) {
        self.credits_milli = self.credits_milli.saturating_sub(cost_milli);
        self.lifetime_spent_milli = self.lifetime_spent_milli.saturating_add(cost_milli);
    }

    fn refund(&mut self, refund_milli: i64) {
        self.credits_milli = self.credits_milli.saturating_add(refund_milli);
    }

    fn record_tick_income(&mut self, tick_income_milli: i64, alloy_sold_milli: i64) {
        self.credits_milli = self.credits_milli.saturating_add(tick_income_milli);
        self.lifetime_revenue_milli = self
            .lifetime_revenue_milli
            .saturating_add(tick_income_milli);
        self.lifetime_alloy_exported_milli = self
            .lifetime_alloy_exported_milli
            .saturating_add(alloy_sold_milli);

        if let Some(slot) = self.income_ring.get_mut(self.ring_cursor) {
            *slot = tick_income_milli;
        }
        self.ring_cursor = (self.ring_cursor + 1) % self.income_ring.len();
        self.credits_per_sec_milli = self
            .income_ring
            .iter()
            .copied()
            .fold(0i64, i64::saturating_add);
    }
}

#[derive(Serialize)]
struct CanonicalState<'a> {
    tick: Tick,
    profile: &'a PlanetProfile,
    ruleset: &'a RulesetConfig,
    terrain: &'a TerrainGrid,
    buildings: &'a BTreeMap<TilePos, Building>,
    treasury: &'a CompanyTreasury,
}

#[derive(Deserialize)]
struct CanonicalStateOwned {
    tick: Tick,
    profile: PlanetProfile,
    ruleset: RulesetConfig,
    terrain: TerrainGrid,
    buildings: BTreeMap<TilePos, Building>,
    treasury: CompanyTreasury,
}

/// Errors produced when decoding or validating a canonical `SimWorld` snapshot.
#[derive(Debug)]
pub enum SnapshotError {
    Postcard(postcard::Error),
    InvalidProfile(ProfileError),
    InvalidRuleset(RulesetError),
    TerrainDimensionMismatch,
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Postcard(err) => write!(f, "failed to decode canonical world bytes: {err}"),
            Self::InvalidProfile(err) => {
                write!(f, "snapshot contains invalid planet profile: {err}")
            }
            Self::InvalidRuleset(err) => {
                write!(f, "snapshot contains invalid ruleset config: {err}")
            }
            Self::TerrainDimensionMismatch => {
                write!(
                    f,
                    "snapshot terrain grid dimensions do not match planet profile"
                )
            }
        }
    }
}

impl std::error::Error for SnapshotError {}

/// Complete authoritative simulation state for a single planet session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimWorld {
    tick: Tick,
    profile: PlanetProfile,
    ruleset: RulesetConfig,
    terrain: TerrainGrid,
    buildings: BTreeMap<TilePos, Building>,
    networks: BTreeMap<TilePos, NetworkId>,
    treasury: CompanyTreasury,
}

impl SimWorld {
    /// Spawn a fresh deterministic world from a validated `PlanetProfile` using vanilla rules.
    pub fn new(profile: PlanetProfile) -> Self {
        Self::with_ruleset(profile, RulesetConfig::default())
    }

    /// Spawn a fresh deterministic world with custom data-driven economy [`RulesetConfig`].
    pub fn with_ruleset(profile: PlanetProfile, ruleset: RulesetConfig) -> Self {
        let terrain = TerrainGrid::generate(&profile);
        let treasury = CompanyTreasury::new(profile.starting_credits_milli);
        Self {
            tick: Tick(0),
            profile,
            ruleset,
            terrain,
            buildings: BTreeMap::new(),
            networks: BTreeMap::new(),
            treasury,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_terrain(profile: PlanetProfile, terrain: TerrainGrid) -> Self {
        let treasury = CompanyTreasury::new(profile.starting_credits_milli);
        Self {
            tick: Tick(0),
            profile,
            ruleset: RulesetConfig::default(),
            terrain,
            buildings: BTreeMap::new(),
            networks: BTreeMap::new(),
            treasury,
        }
    }

    pub const fn tick(&self) -> Tick {
        self.tick
    }

    pub const fn profile(&self) -> &PlanetProfile {
        &self.profile
    }

    pub const fn ruleset(&self) -> &RulesetConfig {
        &self.ruleset
    }

    pub const fn terrain(&self) -> &TerrainGrid {
        &self.terrain
    }

    pub const fn buildings(&self) -> &BTreeMap<TilePos, Building> {
        &self.buildings
    }

    pub fn building_at(&self, pos: TilePos) -> Option<&Building> {
        self.buildings.get(&pos)
    }

    pub const fn networks(&self) -> &BTreeMap<TilePos, NetworkId> {
        &self.networks
    }

    pub const fn treasury(&self) -> &CompanyTreasury {
        &self.treasury
    }

    /// Atomically validate and commit a single player command at `tick`.
    pub fn apply_command(
        &mut self,
        tick: Tick,
        player_id: PlayerId,
        cmd: PlayerCommand,
    ) -> Result<SimEvent, CommandError> {
        if tick != self.tick {
            return Err(CommandError::StaleTick {
                expected: self.tick,
                received: tick,
            });
        }

        match cmd {
            PlayerCommand::PlaceBuilding { pos, kind } => {
                let Some(terrain) = self.terrain.get(pos) else {
                    return Err(CommandError::OutOfBounds { pos });
                };
                if !terrain.is_buildable() {
                    return Err(CommandError::UnbuildableTerrain { pos, terrain });
                }
                if self.buildings.contains_key(&pos) {
                    return Err(CommandError::TileOccupied { pos });
                }
                if kind == BuildingKind::Extractor && terrain.resource_kind().is_none() {
                    return Err(CommandError::NoResourceDeposit { pos, terrain });
                }
                let cost_milli = self.ruleset.build_cost_milli(kind);
                if self.treasury.credits_milli < cost_milli {
                    return Err(CommandError::InsufficientCredits {
                        required_milli: cost_milli,
                        available_milli: self.treasury.credits_milli,
                    });
                }

                // Atomic commit point: all preconditions have been validated.
                self.treasury.spend(cost_milli);
                self.buildings.insert(pos, Building::new(kind, player_id));
                Ok(SimEvent::BuildingPlaced {
                    tick,
                    player_id,
                    pos,
                    kind,
                    cost_milli,
                })
            }
            PlayerCommand::DemolishBuilding { pos } => {
                if self.terrain.get(pos).is_none() {
                    return Err(CommandError::OutOfBounds { pos });
                }
                let Some(existing) = self.buildings.get(&pos) else {
                    return Err(CommandError::TileEmpty { pos });
                };
                let kind = existing.kind;
                let refund_milli = self.ruleset.demolish_refund_milli(kind);

                // Atomic commit point.
                self.buildings.remove(&pos);
                self.treasury.refund(refund_milli);
                Ok(SimEvent::BuildingDemolished {
                    tick,
                    player_id,
                    pos,
                    kind,
                    refund_milli,
                })
            }
        }
    }

    /// Advance the simulation by one deterministic 10 Hz tick.
    pub fn step(&mut self) {
        self.networks =
            compute_networks(&self.buildings, self.terrain.width(), self.terrain.height());

        let mut components: BTreeMap<NetworkId, Vec<TilePos>> = BTreeMap::new();
        for (&pos, &net_id) in &self.networks {
            components.entry(net_id).or_default().push(pos);
        }

        let solar = self.profile.solar_efficiency_milli;
        let has_solar = solar > 0;
        let max_processor_intake = scale_milli(self.ruleset.processor_base_intake_milli, solar);
        let ore_per_alloy = self.ruleset.ore_per_alloy.max(1);

        let mut tick_income_milli = 0i64;
        let mut tick_alloy_sold_milli = 0i64;

        for tiles in components.values() {
            let mut extractors = Vec::new();
            let mut processors = Vec::new();
            let mut export_hubs = Vec::new();
            let mut conduits = Vec::new();

            for &pos in tiles {
                if let Some(building) = self.buildings.get(&pos) {
                    match building.kind {
                        BuildingKind::Extractor => extractors.push(pos),
                        BuildingKind::Processor => processors.push(pos),
                        BuildingKind::ExportHub => export_hubs.push(pos),
                        BuildingKind::Conduit => conduits.push(pos),
                    }
                }
            }

            // Conduits are passive network routers and never stall.
            for pos in conduits {
                if let Some(conduit) = self.buildings.get_mut(&pos) {
                    conduit.stall = None;
                }
            }

            let has_processor = !processors.is_empty();
            let has_export_hub = !export_hubs.is_empty();

            // 1. Extractors mine ore into their internal buffer when linked to a Processor.
            for &pos in &extractors {
                let deposit = self.terrain.get(pos).and_then(Terrain::resource_kind);
                let Some(building) = self.buildings.get_mut(&pos) else {
                    continue;
                };
                if !has_solar || !has_processor {
                    building.stall = Some(StallReason::NoPowerOrLink);
                    continue;
                }
                let Some(resource) = deposit else {
                    building.stall = Some(StallReason::NoInput);
                    continue;
                };
                let density = match resource {
                    ResourceKind::IronOre => self.profile.iron_density_milli,
                    ResourceKind::SiliconOre => self.profile.silicon_density_milli,
                    ResourceKind::RefinedAlloy => 0,
                };
                let extracted =
                    scale_milli_squared(self.ruleset.extractor_base_rate_milli, density, solar);
                if extracted <= 0 {
                    building.stall = Some(StallReason::NoInput);
                } else {
                    building.buffer_milli = building
                        .buffer_milli
                        .saturating_add(extracted)
                        .min(self.ruleset.extractor_buffer_cap_milli);
                    building.stall = None;
                }
            }

            // Partition extractors by ore kind (Iron first, then Silicon) in ascending TilePos order.
            let mut iron_extractors = Vec::new();
            let mut silicon_extractors = Vec::new();
            for &pos in &extractors {
                match self.terrain.get(pos).and_then(Terrain::resource_kind) {
                    Some(ResourceKind::IronOre) => iron_extractors.push(pos),
                    Some(ResourceKind::SiliconOre) => silicon_extractors.push(pos),
                    _ => {}
                }
            }

            // 2. Processors draw ore from connected extractors and smelt RefinedAlloy (2:1).
            let mut network_alloy_milli = 0i64;
            for &pos in &processors {
                if !has_solar || !has_export_hub {
                    if let Some(proc_building) = self.buildings.get_mut(&pos) {
                        proc_building.stall = Some(StallReason::NoPowerOrLink);
                    }
                    continue;
                }

                let mut remaining_need = max_processor_intake;
                let mut pulled_ore = 0i64;

                for &ext_pos in iron_extractors.iter().chain(silicon_extractors.iter()) {
                    if remaining_need <= 0 {
                        break;
                    }
                    if let Some(ext) = self.buildings.get_mut(&ext_pos)
                        && ext.buffer_milli > 0
                    {
                        let take = ext.buffer_milli.min(remaining_need);
                        ext.buffer_milli = ext.buffer_milli.saturating_sub(take);
                        pulled_ore = pulled_ore.saturating_add(take);
                        remaining_need = remaining_need.saturating_sub(take);
                    }
                }

                if let Some(proc_building) = self.buildings.get_mut(&pos) {
                    let available_ore = proc_building.buffer_milli.saturating_add(pulled_ore);
                    let alloy_produced = available_ore / ore_per_alloy;
                    let ore_consumed = alloy_produced.saturating_mul(ore_per_alloy);
                    proc_building.buffer_milli = available_ore.saturating_sub(ore_consumed);

                    if pulled_ore == 0 && alloy_produced == 0 {
                        proc_building.stall = Some(StallReason::NoInput);
                    } else {
                        network_alloy_milli = network_alloy_milli.saturating_add(alloy_produced);
                        proc_building.stall = None;
                    }
                }
            }

            // 3. ExportHubs sell refined alloy produced in this network into CompanyTreasury.
            let hub_count = export_hubs.len() as i64;
            let mut remaining_alloy = network_alloy_milli;
            for (idx, &pos) in export_hubs.iter().enumerate() {
                let Some(hub) = self.buildings.get_mut(&pos) else {
                    continue;
                };
                if !has_solar || !has_processor {
                    hub.stall = Some(StallReason::NoPowerOrLink);
                    continue;
                }
                if remaining_alloy <= 0 {
                    hub.stall = Some(StallReason::NoInput);
                    continue;
                }
                let remaining_hubs = hub_count - idx as i64;
                let sold = (remaining_alloy + remaining_hubs - 1) / remaining_hubs;
                remaining_alloy = remaining_alloy.saturating_sub(sold);
                let revenue = scale_milli(sold, self.ruleset.alloy_price_milli);
                tick_income_milli = tick_income_milli.saturating_add(revenue);
                tick_alloy_sold_milli = tick_alloy_sold_milli.saturating_add(sold);
                hub.stall = None;
            }
        }

        self.treasury
            .record_tick_income(tick_income_milli, tick_alloy_sold_milli);
        self.tick = self.tick.next();
    }

    /// Canonical `postcard`-serialized authoritative state bytes.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, postcard::Error> {
        let snapshot = CanonicalState {
            tick: self.tick,
            profile: &self.profile,
            ruleset: &self.ruleset,
            terrain: &self.terrain,
            buildings: &self.buildings,
            treasury: &self.treasury,
        };
        postcard::to_allocvec(&snapshot)
    }

    /// Reconstruct an exact lockstep `SimWorld` from canonical `postcard` snapshot bytes.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, SnapshotError> {
        let state: CanonicalStateOwned =
            postcard::from_bytes(bytes).map_err(SnapshotError::Postcard)?;
        state
            .profile
            .validate()
            .map_err(SnapshotError::InvalidProfile)?;
        state
            .ruleset
            .validate()
            .map_err(SnapshotError::InvalidRuleset)?;

        let expected_len = (state.profile.width as usize)
            .checked_mul(state.profile.height as usize)
            .ok_or(SnapshotError::TerrainDimensionMismatch)?;
        if state.terrain.width() != state.profile.width
            || state.terrain.height() != state.profile.height
            || state.terrain.len() != expected_len
        {
            return Err(SnapshotError::TerrainDimensionMismatch);
        }

        let networks = compute_networks(
            &state.buildings,
            state.terrain.width(),
            state.terrain.height(),
        );

        Ok(Self {
            tick: state.tick,
            profile: state.profile,
            ruleset: state.ruleset,
            terrain: state.terrain,
            buildings: state.buildings,
            networks,
            treasury: state.treasury,
        })
    }

    /// Deterministic `blake3` digest over canonical `postcard`-serialized simulation state.
    pub fn state_hash(&self) -> [u8; 32] {
        match self.canonical_bytes() {
            Ok(bytes) => *blake3::hash(&bytes).as_bytes(),
            Err(_) => *blake3::hash(b"chokeprice:sim_core:serialize_error").as_bytes(),
        }
    }
}

fn scale_milli(value: i64, factor_milli: i64) -> i64 {
    let scaled =
        i128::from(value).saturating_mul(i128::from(factor_milli)) / i128::from(MILLI_UNIT);
    scaled.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

fn scale_milli_squared(value: i64, factor_a_milli: i64, factor_b_milli: i64) -> i64 {
    let denom = i128::from(MILLI_UNIT) * i128::from(MILLI_UNIT);
    let scaled = i128::from(value)
        .saturating_mul(i128::from(factor_a_milli))
        .saturating_mul(i128::from(factor_b_milli))
        / denom;
    scaled.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::economy::{
        COST_CONDUIT_MILLI, COST_EXPORT_HUB_MILLI, COST_EXTRACTOR_MILLI, COST_PROCESSOR_MILLI,
    };
    use crate::types::{BuildingKind, StallReason, Terrain};

    fn test_profile(starting_credits_milli: i64) -> PlanetProfile {
        PlanetProfile {
            id: "test_mars".to_owned(),
            name: "Test Mars".to_owned(),
            seed: 7,
            width: 8,
            height: 8,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli,
        }
    }

    fn flat_world(starting_credits_milli: i64) -> SimWorld {
        let profile = test_profile(starting_credits_milli);
        let mut terrain = TerrainGrid::filled(profile.width, profile.height, Terrain::MarsRegolith);
        terrain.set(TilePos::new(1, 2), Terrain::IronSeam);
        terrain.set(TilePos::new(1, 4), Terrain::SiliconVein);
        terrain.set(TilePos::new(6, 6), Terrain::BasaltRidge);
        SimWorld::with_terrain(profile, terrain)
    }

    #[test]
    fn rejects_invalid_commands_without_mutating_state_hash() {
        let mut world = flat_world(500_000);
        let p1 = PlayerId(1);
        let baseline_hash = world.state_hash();

        // Stale tick
        assert_eq!(
            world.apply_command(
                Tick(1),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(2, 2),
                    kind: BuildingKind::Conduit,
                }
            ),
            Err(CommandError::StaleTick {
                expected: Tick(0),
                received: Tick(1),
            })
        );
        assert_eq!(world.state_hash(), baseline_hash);

        // Out of bounds
        assert_eq!(
            world.apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(8, 0),
                    kind: BuildingKind::Conduit,
                }
            ),
            Err(CommandError::OutOfBounds {
                pos: TilePos::new(8, 0),
            })
        );
        assert_eq!(world.state_hash(), baseline_hash);

        // Unbuildable BasaltRidge
        assert_eq!(
            world.apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(6, 6),
                    kind: BuildingKind::Conduit,
                }
            ),
            Err(CommandError::UnbuildableTerrain {
                pos: TilePos::new(6, 6),
                terrain: Terrain::BasaltRidge,
            })
        );
        assert_eq!(world.state_hash(), baseline_hash);

        // Extractor off resource deposit
        assert_eq!(
            world.apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(2, 2),
                    kind: BuildingKind::Extractor,
                }
            ),
            Err(CommandError::NoResourceDeposit {
                pos: TilePos::new(2, 2),
                terrain: Terrain::MarsRegolith,
            })
        );
        assert_eq!(world.state_hash(), baseline_hash);

        // Demolish empty tile
        assert_eq!(
            world.apply_command(
                Tick(0),
                p1,
                PlayerCommand::DemolishBuilding {
                    pos: TilePos::new(2, 2),
                }
            ),
            Err(CommandError::TileEmpty {
                pos: TilePos::new(2, 2),
            })
        );
        assert_eq!(world.state_hash(), baseline_hash);

        // Insufficient credits
        let mut broke = flat_world(10_000);
        let broke_hash = broke.state_hash();
        assert_eq!(
            broke.apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(2, 2),
                    kind: BuildingKind::Processor,
                }
            ),
            Err(CommandError::InsufficientCredits {
                required_milli: COST_PROCESSOR_MILLI,
                available_milli: 10_000,
            })
        );
        assert_eq!(broke.state_hash(), broke_hash);
    }

    #[test]
    fn place_deducts_exact_cost_and_demolish_refunds_fifty_percent() {
        let mut world = flat_world(2_000_000);
        let p1 = PlayerId(1);
        let placements = [
            (
                TilePos::new(1, 2),
                BuildingKind::Extractor,
                COST_EXTRACTOR_MILLI,
            ),
            (
                TilePos::new(2, 2),
                BuildingKind::Conduit,
                COST_CONDUIT_MILLI,
            ),
            (
                TilePos::new(3, 2),
                BuildingKind::Processor,
                COST_PROCESSOR_MILLI,
            ),
            (
                TilePos::new(4, 2),
                BuildingKind::ExportHub,
                COST_EXPORT_HUB_MILLI,
            ),
        ];

        let mut expected_credits = 2_000_000;
        for (pos, kind, cost) in placements {
            let ev = world
                .apply_command(Tick(0), p1, PlayerCommand::PlaceBuilding { pos, kind })
                .expect("placement should succeed");
            expected_credits -= cost;
            assert_eq!(
                ev,
                SimEvent::BuildingPlaced {
                    tick: Tick(0),
                    player_id: p1,
                    pos,
                    kind,
                    cost_milli: cost,
                }
            );
            assert_eq!(world.treasury().credits_milli, expected_credits);
        }

        for (pos, kind, cost) in placements {
            let ev = world
                .apply_command(Tick(0), p1, PlayerCommand::DemolishBuilding { pos })
                .expect("demolish should succeed");
            let refund = cost / 2;
            expected_credits += refund;
            assert_eq!(
                ev,
                SimEvent::BuildingDemolished {
                    tick: Tick(0),
                    player_id: p1,
                    pos,
                    kind,
                    refund_milli: refund,
                }
            );
            assert_eq!(world.treasury().credits_milli, expected_credits);
            assert!(world.building_at(pos).is_none());
        }
    }

    #[test]
    fn atomic_race_two_players_same_tile_same_tick() {
        let mut world = flat_world(2_000_000);
        let target = TilePos::new(3, 3);
        let cmd = PlayerCommand::PlaceBuilding {
            pos: target,
            kind: BuildingKind::Processor,
        };

        let first = world.apply_command(Tick(0), PlayerId(1), cmd);
        let second = world.apply_command(Tick(0), PlayerId(2), cmd);

        assert!(first.is_ok(), "first player must succeed");
        assert_eq!(second, Err(CommandError::TileOccupied { pos: target }));
        assert_eq!(
            world.building_at(target).map(|b| b.placed_by),
            Some(PlayerId(1))
        );
        assert_eq!(
            world.treasury().credits_milli,
            2_000_000 - COST_PROCESSOR_MILLI
        );
    }

    #[test]
    fn atomic_race_two_players_last_credits_same_tick() {
        // Enough for exactly one ExportHub, not two.
        let starting = COST_EXPORT_HUB_MILLI + 50_000;
        let mut world = flat_world(starting);

        let first = world.apply_command(
            Tick(0),
            PlayerId(1),
            PlayerCommand::PlaceBuilding {
                pos: TilePos::new(2, 2),
                kind: BuildingKind::ExportHub,
            },
        );
        let second = world.apply_command(
            Tick(0),
            PlayerId(2),
            PlayerCommand::PlaceBuilding {
                pos: TilePos::new(4, 2),
                kind: BuildingKind::ExportHub,
            },
        );

        assert!(first.is_ok(), "first purchase must succeed");
        assert_eq!(
            second,
            Err(CommandError::InsufficientCredits {
                required_milli: COST_EXPORT_HUB_MILLI,
                available_milli: 50_000,
            })
        );
        assert_eq!(world.treasury().credits_milli, 50_000);
        assert!(world.building_at(TilePos::new(2, 2)).is_some());
        assert!(world.building_at(TilePos::new(4, 2)).is_none());
    }

    #[test]
    fn connected_chain_extracts_smelts_exports_and_tracks_rolling_rate() {
        let mut world = flat_world(2_000_000);
        let p = PlayerId(1);
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(1, 2),
                    kind: BuildingKind::Extractor,
                },
            )
            .expect("extractor on iron seam");
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(2, 2),
                    kind: BuildingKind::Conduit,
                },
            )
            .expect("conduit 1");
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(3, 2),
                    kind: BuildingKind::Processor,
                },
            )
            .expect("processor");
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(4, 2),
                    kind: BuildingKind::Conduit,
                },
            )
            .expect("conduit 2");
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(5, 2),
                    kind: BuildingKind::ExportHub,
                },
            )
            .expect("export hub");

        let credits_before_sim = world.treasury().credits_milli;

        // 1 Iron Extractor (1.000 density, 0.900 solar): 180 milli-ore/tick
        // -> 1 Processor (0.900 solar, 2 ore -> 1 alloy): 90 milli-alloy/tick
        // -> 1 ExportHub (15_000 milli-cr / 1_000 alloy): 1_350 milli-cr/tick = 13_500 milli-cr/sec
        for _ in 0..10 {
            world.step();
        }

        assert_eq!(world.tick(), Tick(10));
        assert_eq!(world.treasury().credits_per_sec_milli, 13_500);
        assert_eq!(world.treasury().lifetime_revenue_milli, 13_500);
        assert_eq!(world.treasury().credits_milli, credits_before_sim + 13_500);
        for x in 1..=5 {
            assert_eq!(
                world.building_at(TilePos::new(x, 2)).and_then(|b| b.stall),
                None,
                "building at ({x}, 2) should not be stalled"
            );
        }

        // Sever the network by demolishing conduit (2, 2) and run 10 ticks.
        world
            .apply_command(
                Tick(10),
                p,
                PlayerCommand::DemolishBuilding {
                    pos: TilePos::new(2, 2),
                },
            )
            .expect("demolish conduit");
        for _ in 0..10 {
            world.step();
        }

        assert_eq!(world.treasury().credits_per_sec_milli, 0);
        assert_eq!(
            world.building_at(TilePos::new(1, 2)).and_then(|b| b.stall),
            Some(StallReason::NoPowerOrLink)
        );
        assert_eq!(
            world.building_at(TilePos::new(3, 2)).and_then(|b| b.stall),
            Some(StallReason::NoInput)
        );
        assert_eq!(
            world.building_at(TilePos::new(5, 2)).and_then(|b| b.stall),
            Some(StallReason::NoInput)
        );
    }

    #[test]
    fn stall_reasons_for_unlinked_and_starved_buildings() {
        let mut world = flat_world(2_000_000);
        let p = PlayerId(1);

        // Lone Extractor at (1, 2) -> NoPowerOrLink
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(1, 2),
                    kind: BuildingKind::Extractor,
                },
            )
            .expect("lone extractor");
        // Lone Processor at (5, 0) -> NoPowerOrLink
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(5, 0),
                    kind: BuildingKind::Processor,
                },
            )
            .expect("lone processor");
        // Lone ExportHub at (7, 0) -> NoPowerOrLink
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(7, 0),
                    kind: BuildingKind::ExportHub,
                },
            )
            .expect("lone hub");
        // Connected Processor + ExportHub without Extractor at (3, 5)-(4, 5) -> NoInput
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(3, 5),
                    kind: BuildingKind::Processor,
                },
            )
            .expect("starved processor");
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(4, 5),
                    kind: BuildingKind::ExportHub,
                },
            )
            .expect("starved hub");

        world.step();

        assert_eq!(
            world.building_at(TilePos::new(1, 2)).and_then(|b| b.stall),
            Some(StallReason::NoPowerOrLink)
        );
        assert_eq!(
            world.building_at(TilePos::new(5, 0)).and_then(|b| b.stall),
            Some(StallReason::NoPowerOrLink)
        );
        assert_eq!(
            world.building_at(TilePos::new(7, 0)).and_then(|b| b.stall),
            Some(StallReason::NoPowerOrLink)
        );
        assert_eq!(
            world.building_at(TilePos::new(3, 5)).and_then(|b| b.stall),
            Some(StallReason::NoInput)
        );
        assert_eq!(
            world.building_at(TilePos::new(4, 5)).and_then(|b| b.stall),
            Some(StallReason::NoInput)
        );
    }

    #[test]
    fn state_hash_matches_canonical_postcard_bytes_and_changes_on_mutation() {
        let mut world = flat_world(2_000_000);
        let clone = world.clone();

        let bytes = world
            .canonical_bytes()
            .expect("canonical serialization must succeed");
        let expected = *blake3::hash(&bytes).as_bytes();
        assert_eq!(world.state_hash(), expected);
        assert_eq!(world.state_hash(), clone.state_hash());

        world
            .apply_command(
                Tick(0),
                PlayerId(1),
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(2, 2),
                    kind: BuildingKind::Conduit,
                },
            )
            .expect("place conduit");
        let after_place = world.state_hash();
        assert_ne!(after_place, expected);

        world.step();
        assert_ne!(world.state_hash(), after_place);
    }

    #[test]
    fn silicon_vein_chain_and_zero_solar_stall() {
        let mut world = flat_world(2_000_000);
        let p = PlayerId(1);
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(1, 4),
                    kind: BuildingKind::Extractor,
                },
            )
            .expect("extractor on silicon vein");
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(2, 4),
                    kind: BuildingKind::Processor,
                },
            )
            .expect("processor");
        world
            .apply_command(
                Tick(0),
                p,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(3, 4),
                    kind: BuildingKind::ExportHub,
                },
            )
            .expect("hub");

        // Silicon: 200 * 800 * 900 / 1_000_000 = 144 ore/tick -> 72 alloy/tick -> 1_080 cr/tick = 10_800 cr/s
        for _ in 0..10 {
            world.step();
        }
        assert_eq!(world.treasury().credits_per_sec_milli, 10_800);

        // Zero solar efficiency stalls every powered production building.
        let mut dark_profile = test_profile(2_000_000);
        dark_profile.solar_efficiency_milli = 0;
        let mut terrain = TerrainGrid::filled(
            dark_profile.width,
            dark_profile.height,
            Terrain::MarsRegolith,
        );
        terrain.set(TilePos::new(1, 2), Terrain::IronSeam);
        let mut dark = SimWorld::with_terrain(dark_profile, terrain);
        dark.apply_command(
            Tick(0),
            p,
            PlayerCommand::PlaceBuilding {
                pos: TilePos::new(1, 2),
                kind: BuildingKind::Extractor,
            },
        )
        .expect("dark extractor");
        dark.apply_command(
            Tick(0),
            p,
            PlayerCommand::PlaceBuilding {
                pos: TilePos::new(2, 2),
                kind: BuildingKind::Processor,
            },
        )
        .expect("dark processor");
        dark.apply_command(
            Tick(0),
            p,
            PlayerCommand::PlaceBuilding {
                pos: TilePos::new(3, 2),
                kind: BuildingKind::ExportHub,
            },
        )
        .expect("dark hub");
        dark.step();

        assert_eq!(dark.treasury().credits_per_sec_milli, 0);
        for x in 1..=3 {
            assert_eq!(
                dark.building_at(TilePos::new(x, 2)).and_then(|b| b.stall),
                Some(StallReason::NoPowerOrLink)
            );
        }
    }

    #[test]
    fn canonical_snapshot_round_trips_exact_state_and_hash() {
        let mut world = flat_world(2_000_000);
        let p1 = PlayerId(1);
        world
            .apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(1, 2),
                    kind: BuildingKind::Extractor,
                },
            )
            .expect("extractor");
        world
            .apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(2, 2),
                    kind: BuildingKind::Processor,
                },
            )
            .expect("processor");
        world
            .apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(3, 2),
                    kind: BuildingKind::ExportHub,
                },
            )
            .expect("hub");
        for _ in 0..15 {
            world.step();
        }

        let bytes = world.canonical_bytes().expect("serialize canonical bytes");
        let restored = SimWorld::from_canonical_bytes(&bytes).expect("restore canonical bytes");

        assert_eq!(restored, world);
        assert_eq!(restored.state_hash(), world.state_hash());
        assert_eq!(restored.tick(), Tick(15));
    }

    #[test]
    fn sim_world_with_custom_ruleset_overrides_costs_production_and_state_hash() {
        // Arrange
        let profile = test_profile(2_000_000);
        let vanilla_world = SimWorld::new(profile.clone());
        let custom_ruleset = RulesetConfig::from_ron_str(
            r#"
            (
                cost_conduit_milli: 1_000,
                demolish_refund_ratio_milli: 800,
                alloy_price_milli: 30_000,
            )
            "#,
        )
        .expect("custom ruleset must parse");
        let mut custom_world = SimWorld::with_ruleset(profile, custom_ruleset);

        // Act
        assert_ne!(custom_world.state_hash(), vanilla_world.state_hash());
        let open_pos = custom_world
            .terrain()
            .iter()
            .find_map(|(pos, t)| (t == Terrain::MarsRegolith).then_some(pos))
            .expect("open regolith tile");

        let placed = custom_world
            .apply_command(
                Tick(0),
                PlayerId(1),
                PlayerCommand::PlaceBuilding {
                    pos: open_pos,
                    kind: BuildingKind::Conduit,
                },
            )
            .expect("place conduit under custom ruleset");
        let demolished = custom_world
            .apply_command(
                Tick(0),
                PlayerId(1),
                PlayerCommand::DemolishBuilding { pos: open_pos },
            )
            .expect("demolish conduit under custom ruleset");

        // Assert
        assert_eq!(
            placed,
            SimEvent::BuildingPlaced {
                tick: Tick(0),
                player_id: PlayerId(1),
                pos: open_pos,
                kind: BuildingKind::Conduit,
                cost_milli: 1_000,
            }
        );
        assert_eq!(
            demolished,
            SimEvent::BuildingDemolished {
                tick: Tick(0),
                player_id: PlayerId(1),
                pos: open_pos,
                kind: BuildingKind::Conduit,
                refund_milli: 800,
            }
        );
        assert_eq!(custom_world.treasury().credits_milli, 2_000_000 - 200);

        let bytes = custom_world.canonical_bytes().expect("canonical bytes");
        let restored =
            SimWorld::from_canonical_bytes(&bytes).expect("restore custom ruleset world");
        assert_eq!(restored.ruleset(), &custom_ruleset);
        assert_eq!(restored.state_hash(), custom_world.state_hash());
    }
}
