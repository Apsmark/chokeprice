// SPDX-License-Identifier: MPL-2.0
//! Pure deterministic simulation core for Chokeprice.
//!
//! Intentionally contains zero rendering or networking dependencies.

pub mod command;
pub mod economy;
pub mod mapgen;
pub mod mods;
pub mod network;
pub mod profile;
pub mod save;
pub mod types;
pub mod world;

pub use command::{CommandError, PlayerCommand, SimEvent};
pub use economy::{RulesetConfig, RulesetError, RulesetOverride};
pub use mapgen::TerrainGrid;
pub use mods::{
    ModManifest, ModManifestError, ModStamp, compute_mod_set_hash, is_valid_mod_id,
    is_valid_semver_triple, vanilla_mod_set_hash,
};
pub use network::compute_networks;
pub use profile::{PlanetProfile, ProfileError};
pub use save::{
    MAX_SAVE_HEADER_BYTES, SAVE_ENVELOPE_PREFIX_LEN, SAVE_FORMAT_VERSION, SAVE_MAGIC, SaveError,
    SaveHeader, decode_save, encode_save, peek_header,
};
pub use types::{
    Building, BuildingKind, MILLI_UNIT, NetworkId, PlayerId, ResourceKind, StallReason,
    TICKS_PER_SECOND, Terrain, Tick, TilePos,
};
pub use world::{CompanyTreasury, SimWorld, SnapshotError};

#[cfg(test)]
mod tests {
    use super::MILLI_UNIT;

    #[test]
    fn milli_unit_scale_is_one_thousand() {
        assert_eq!(MILLI_UNIT, 1_000);
    }
}
