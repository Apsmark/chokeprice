// SPDX-License-Identifier: MPL-2.0
//! Versioned binary `.cpsave` envelope encoding, header-only peeking, and hash-verified loading.

use core::fmt;

use serde::{Deserialize, Serialize};

use crate::mods::ModStamp;
use crate::types::Tick;
use crate::world::{SimWorld, SnapshotError};

/// Four-byte magic header identifying Chokeprice `.cpsave` files.
pub const SAVE_MAGIC: [u8; 4] = *b"CPSV";
/// Current `.cpsave` envelope format version.
pub const SAVE_FORMAT_VERSION: u32 = 1;
/// Fixed byte length of `[magic(4) | version(4) | header_len(4)]`.
pub const SAVE_ENVELOPE_PREFIX_LEN: usize = 12;
/// Hard safety cap on serialized [`SaveHeader`] length before allocation/decoding (256 KiB).
pub const MAX_SAVE_HEADER_BYTES: usize = 256 * 1024;

/// Metadata header stored at the front of every `.cpsave` file for fast save-browser peeks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveHeader {
    pub save_name: String,
    pub planet_id: String,
    pub planet_name: String,
    pub tick: Tick,
    pub credits_milli: i64,
    pub building_count: u32,
    /// Caller-supplied Unix timestamp in seconds (never sampled inside `sim_core`).
    pub saved_unix_secs: u64,
    pub active_mods: Vec<ModStamp>,
    pub state_hash: [u8; 32],
}

/// Errors produced when encoding, peeking, or decoding a `.cpsave` payload.
#[derive(Debug)]
pub enum SaveError {
    TruncatedEnvelope {
        actual_len: usize,
    },
    InvalidMagic([u8; 4]),
    UnsupportedVersion(u32),
    HeaderTooLarge {
        header_len: u32,
        max: usize,
    },
    EmptySaveName,
    BuildingCountOverflow,
    Postcard(postcard::Error),
    WorldDecode(SnapshotError),
    StateHashMismatch {
        expected: [u8; 32],
        actual: [u8; 32],
    },
    HeaderMetadataMismatch(&'static str),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TruncatedEnvelope { actual_len } => {
                write!(f, "save buffer is truncated ({actual_len} bytes)")
            }
            Self::InvalidMagic(magic) => {
                write!(f, "invalid save magic bytes: {magic:?}")
            }
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported save format version: {version}")
            }
            Self::HeaderTooLarge { header_len, max } => {
                write!(
                    f,
                    "save header length {header_len} exceeds safety limit of {max} bytes"
                )
            }
            Self::EmptySaveName => write!(f, "save_name must not be empty"),
            Self::BuildingCountOverflow => {
                write!(f, "building count exceeds u32::MAX")
            }
            Self::Postcard(err) => write!(f, "failed to encode/decode save postcard data: {err}"),
            Self::WorldDecode(err) => write!(f, "failed to decode saved SimWorld: {err}"),
            Self::StateHashMismatch { .. } => {
                write!(f, "saved SimWorld payload failed blake3 integrity check")
            }
            Self::HeaderMetadataMismatch(field) => {
                write!(
                    f,
                    "save header field '{field}' does not match restored world"
                )
            }
        }
    }
}

impl std::error::Error for SaveError {}

/// Encode `world` and metadata into a versioned `.cpsave` binary envelope.
///
/// The caller must supply `saved_unix_secs` explicitly so `sim_core` remains free of
/// wall-clock dependencies.
///
/// # Errors
///
/// Returns [`SaveError::EmptySaveName`] if `save_name` is blank,
/// [`SaveError::BuildingCountOverflow`] if building count exceeds `u32::MAX`,
/// [`SaveError::HeaderTooLarge`] if serialized [`SaveHeader`] exceeds [`MAX_SAVE_HEADER_BYTES`],
/// or [`SaveError::Postcard`] if canonical serialization fails.
pub fn encode_save(
    world: &SimWorld,
    save_name: &str,
    saved_unix_secs: u64,
    active_mods: &[ModStamp],
) -> Result<Vec<u8>, SaveError> {
    if save_name.trim().is_empty() {
        return Err(SaveError::EmptySaveName);
    }

    let building_count =
        u32::try_from(world.buildings().len()).map_err(|_| SaveError::BuildingCountOverflow)?;

    let world_bytes = world.canonical_bytes().map_err(SaveError::Postcard)?;
    let state_hash = *blake3::hash(&world_bytes).as_bytes();

    let mut canonical_mods = active_mods.to_vec();
    canonical_mods.sort();

    let profile = world.profile();
    let header = SaveHeader {
        save_name: save_name.to_owned(),
        planet_id: profile.id.clone(),
        planet_name: profile.name.clone(),
        tick: world.tick(),
        credits_milli: world.treasury().credits_milli,
        building_count,
        saved_unix_secs,
        active_mods: canonical_mods,
        state_hash,
    };

    let header_bytes = postcard::to_allocvec(&header).map_err(SaveError::Postcard)?;
    if header_bytes.len() > MAX_SAVE_HEADER_BYTES {
        return Err(SaveError::HeaderTooLarge {
            header_len: u32::try_from(header_bytes.len()).unwrap_or(u32::MAX),
            max: MAX_SAVE_HEADER_BYTES,
        });
    }
    let header_len = u32::try_from(header_bytes.len()).map_err(|_| SaveError::HeaderTooLarge {
        header_len: u32::MAX,
        max: MAX_SAVE_HEADER_BYTES,
    })?;

    let mut out = Vec::with_capacity(
        SAVE_ENVELOPE_PREFIX_LEN
            .saturating_add(header_bytes.len())
            .saturating_add(world_bytes.len()),
    );
    out.extend_from_slice(&SAVE_MAGIC);
    out.extend_from_slice(&SAVE_FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&header_len.to_le_bytes());
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(&world_bytes);
    Ok(out)
}

/// Read and validate only the [`SaveHeader`] from `.cpsave` bytes without deserializing `SimWorld`.
///
/// # Errors
///
/// Returns [`SaveError`] if the envelope prefix is truncated, the magic/version is unsupported,
/// the declared header exceeds [`MAX_SAVE_HEADER_BYTES`], or header decoding fails.
pub fn peek_header(bytes: &[u8]) -> Result<SaveHeader, SaveError> {
    let (header, _payload) = parse_envelope(bytes)?;
    Ok(header)
}

/// Decode and integrity-verify a complete `.cpsave` buffer into `(SaveHeader, SimWorld)`.
///
/// # Errors
///
/// Returns [`SaveError`] if the envelope is malformed, `blake3` checksum verification fails,
/// `SimWorld::from_canonical_bytes` fails, or summary metadata in [`SaveHeader`] disagrees with
/// the restored world.
pub fn decode_save(bytes: &[u8]) -> Result<(SaveHeader, SimWorld), SaveError> {
    let (header, payload_bytes) = parse_envelope(bytes)?;

    let raw_payload_hash = *blake3::hash(payload_bytes).as_bytes();
    if raw_payload_hash != header.state_hash {
        return Err(SaveError::StateHashMismatch {
            expected: header.state_hash,
            actual: raw_payload_hash,
        });
    }

    let world = SimWorld::from_canonical_bytes(payload_bytes).map_err(SaveError::WorldDecode)?;
    let restored_hash = world.state_hash();
    if restored_hash != header.state_hash {
        return Err(SaveError::StateHashMismatch {
            expected: header.state_hash,
            actual: restored_hash,
        });
    }

    validate_header_matches_world(&header, &world)?;
    Ok((header, world))
}

fn parse_envelope(bytes: &[u8]) -> Result<(SaveHeader, &[u8]), SaveError> {
    let prefix = bytes
        .get(..SAVE_ENVELOPE_PREFIX_LEN)
        .ok_or(SaveError::TruncatedEnvelope {
            actual_len: bytes.len(),
        })?;

    let magic = read_array4(prefix.get(0..4), bytes.len())?;
    if magic != SAVE_MAGIC {
        return Err(SaveError::InvalidMagic(magic));
    }

    let version = u32::from_le_bytes(read_array4(prefix.get(4..8), bytes.len())?);
    if version != SAVE_FORMAT_VERSION {
        return Err(SaveError::UnsupportedVersion(version));
    }

    let header_len = u32::from_le_bytes(read_array4(prefix.get(8..12), bytes.len())?);
    let header_len_usize = usize::try_from(header_len).map_err(|_| SaveError::HeaderTooLarge {
        header_len,
        max: MAX_SAVE_HEADER_BYTES,
    })?;
    if header_len_usize > MAX_SAVE_HEADER_BYTES {
        return Err(SaveError::HeaderTooLarge {
            header_len,
            max: MAX_SAVE_HEADER_BYTES,
        });
    }

    let header_end = SAVE_ENVELOPE_PREFIX_LEN
        .checked_add(header_len_usize)
        .ok_or(SaveError::TruncatedEnvelope {
            actual_len: bytes.len(),
        })?;
    let header_bytes =
        bytes
            .get(SAVE_ENVELOPE_PREFIX_LEN..header_end)
            .ok_or(SaveError::TruncatedEnvelope {
                actual_len: bytes.len(),
            })?;
    let payload_bytes = bytes
        .get(header_end..)
        .ok_or(SaveError::TruncatedEnvelope {
            actual_len: bytes.len(),
        })?;

    let header: SaveHeader = postcard::from_bytes(header_bytes).map_err(SaveError::Postcard)?;
    if header.save_name.trim().is_empty() {
        return Err(SaveError::EmptySaveName);
    }

    Ok((header, payload_bytes))
}

fn read_array4(slice: Option<&[u8]>, actual_len: usize) -> Result<[u8; 4], SaveError> {
    let Some(bytes) = slice else {
        return Err(SaveError::TruncatedEnvelope { actual_len });
    };
    bytes
        .try_into()
        .map_err(|_| SaveError::TruncatedEnvelope { actual_len })
}

fn validate_header_matches_world(header: &SaveHeader, world: &SimWorld) -> Result<(), SaveError> {
    if header.planet_id != world.profile().id {
        return Err(SaveError::HeaderMetadataMismatch("planet_id"));
    }
    if header.planet_name != world.profile().name {
        return Err(SaveError::HeaderMetadataMismatch("planet_name"));
    }
    if header.tick != world.tick() {
        return Err(SaveError::HeaderMetadataMismatch("tick"));
    }
    if header.credits_milli != world.treasury().credits_milli {
        return Err(SaveError::HeaderMetadataMismatch("credits_milli"));
    }
    let expected_buildings =
        u32::try_from(world.buildings().len()).map_err(|_| SaveError::BuildingCountOverflow)?;
    if header.building_count != expected_buildings {
        return Err(SaveError::HeaderMetadataMismatch("building_count"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::PlayerCommand;
    use crate::mapgen::TerrainGrid;
    use crate::profile::PlanetProfile;
    use crate::types::{BuildingKind, PlayerId, Terrain, TilePos};

    fn sample_world() -> SimWorld {
        let profile = PlanetProfile {
            id: "mars_save_test".to_owned(),
            name: "Mars Save Test".to_owned(),
            seed: 99,
            width: 8,
            height: 8,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        };
        let mut terrain = TerrainGrid::filled(profile.width, profile.height, Terrain::MarsRegolith);
        terrain.set(TilePos::new(1, 2), Terrain::IronSeam);
        let mut world = SimWorld::with_terrain(profile, terrain);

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
            .expect("place extractor");
        world
            .apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(2, 2),
                    kind: BuildingKind::Processor,
                },
            )
            .expect("place processor");
        world
            .apply_command(
                Tick(0),
                p1,
                PlayerCommand::PlaceBuilding {
                    pos: TilePos::new(3, 2),
                    kind: BuildingKind::ExportHub,
                },
            )
            .expect("place export hub");

        for _ in 0..12 {
            world.step();
        }
        world
    }

    fn sample_mods() -> Vec<ModStamp> {
        vec![
            ModStamp {
                id: "zebra_pack".to_owned(),
                version: "1.0.0".to_owned(),
                content_hash: *blake3::hash(b"zebra").as_bytes(),
            },
            ModStamp {
                id: "alpha_pack".to_owned(),
                version: "0.2.0".to_owned(),
                content_hash: *blake3::hash(b"alpha").as_bytes(),
            },
        ]
    }

    #[test]
    fn encode_and_decode_round_trip_preserves_world_and_post_load_determinism() {
        // Arrange
        let mut original = sample_world();
        let mods = sample_mods();

        // Act
        let encoded =
            encode_save(&original, "Sector Seven", 1_797_000_000, &mods).expect("encode .cpsave");
        let (header, mut loaded) = decode_save(&encoded).expect("decode .cpsave");

        // Assert header fields and canonical mod ordering
        assert_eq!(header.save_name, "Sector Seven");
        assert_eq!(header.planet_id, "mars_save_test");
        assert_eq!(header.planet_name, "Mars Save Test");
        assert_eq!(header.tick, Tick(12));
        assert_eq!(header.credits_milli, original.treasury().credits_milli);
        assert_eq!(header.building_count, 3);
        assert_eq!(header.saved_unix_secs, 1_797_000_000);
        assert_eq!(header.active_mods[0].id, "alpha_pack");
        assert_eq!(header.active_mods[1].id, "zebra_pack");
        assert_eq!(header.state_hash, original.state_hash());
        assert_eq!(loaded, original);

        // Post-load stepping parity
        for _ in 0..50 {
            original.step();
            loaded.step();
        }
        assert_eq!(loaded.state_hash(), original.state_hash());
    }

    #[test]
    fn peek_header_decodes_metadata_without_touching_world_payload() {
        // Arrange
        let world = sample_world();
        let mut encoded =
            encode_save(&world, "Quick Peek", 1_797_000_123, &[]).expect("encode .cpsave");
        let header_len = u32::from_le_bytes(
            encoded[8..12]
                .try_into()
                .expect("header_len prefix must exist"),
        ) as usize;
        let payload_offset = SAVE_ENVELOPE_PREFIX_LEN + header_len;
        encoded[payload_offset] ^= 0xFF;

        // Act
        let header = peek_header(&encoded).expect("peek_header must ignore corrupted world bytes");
        let decode_res = decode_save(&encoded);

        // Assert
        assert_eq!(header.save_name, "Quick Peek");
        assert_eq!(header.tick, Tick(12));
        assert_eq!(header.building_count, 3);
        assert_eq!(header.saved_unix_secs, 1_797_000_123);
        assert!(matches!(
            decode_res,
            Err(SaveError::StateHashMismatch { .. })
        ));
    }

    #[test]
    fn rejects_invalid_magic_future_version_zero_version_and_truncated_bytes() {
        // Arrange
        let world = sample_world();
        let valid = encode_save(&world, "Test Slot", 100, &[]).expect("encode .cpsave");

        // Bad magic
        let mut bad_magic = valid.clone();
        bad_magic[0..4].copy_from_slice(b"NOPE");
        assert!(matches!(
            peek_header(&bad_magic),
            Err(SaveError::InvalidMagic(_))
        ));

        // Future version
        let mut future_ver = valid.clone();
        future_ver[4..8].copy_from_slice(&99u32.to_le_bytes());
        assert!(matches!(
            peek_header(&future_ver),
            Err(SaveError::UnsupportedVersion(99))
        ));

        // Zero version
        let mut zero_ver = valid.clone();
        zero_ver[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            peek_header(&zero_ver),
            Err(SaveError::UnsupportedVersion(0))
        ));

        // Oversized header length cap
        let mut huge_header = valid.clone();
        huge_header[8..12].copy_from_slice(&((MAX_SAVE_HEADER_BYTES as u32) + 1).to_le_bytes());
        assert!(matches!(
            peek_header(&huge_header),
            Err(SaveError::HeaderTooLarge { .. })
        ));

        // Truncated prefix & truncated header
        assert!(matches!(
            peek_header(&valid[..8]),
            Err(SaveError::TruncatedEnvelope { actual_len: 8 })
        ));
        assert!(matches!(
            peek_header(&valid[..SAVE_ENVELOPE_PREFIX_LEN + 2]),
            Err(SaveError::TruncatedEnvelope { .. })
        ));

        // Blank save name rejected on encode
        assert!(matches!(
            encode_save(&world, "   ", 100, &[]),
            Err(SaveError::EmptySaveName)
        ));
    }

    #[test]
    fn decode_save_rejects_payload_bitflip_and_state_hash_mismatch() {
        // Arrange
        let world = sample_world();
        let valid = encode_save(&world, "Integrity Test", 42, &[]).expect("encode .cpsave");

        // Flip the final payload byte
        let mut payload_corrupt = valid.clone();
        let last_idx = payload_corrupt.len() - 1;
        payload_corrupt[last_idx] ^= 0x01;
        assert!(matches!(
            decode_save(&payload_corrupt),
            Err(SaveError::StateHashMismatch { .. })
        ));

        // Construct an envelope whose header embeds a mismatched state_hash against a valid payload
        let header_len =
            u32::from_le_bytes(valid[8..12].try_into().expect("header_len bytes")) as usize;
        let payload = &valid[SAVE_ENVELOPE_PREFIX_LEN + header_len..];
        let mut bad_header = peek_header(&valid).expect("peek valid header");
        bad_header.state_hash[0] ^= 0xAA;
        let bad_header_bytes = postcard::to_allocvec(&bad_header).expect("serialize bad header");

        let mut tampered = Vec::new();
        tampered.extend_from_slice(&SAVE_MAGIC);
        tampered.extend_from_slice(&SAVE_FORMAT_VERSION.to_le_bytes());
        tampered.extend_from_slice(&(bad_header_bytes.len() as u32).to_le_bytes());
        tampered.extend_from_slice(&bad_header_bytes);
        tampered.extend_from_slice(payload);

        // Act & Assert
        assert!(matches!(
            decode_save(&tampered),
            Err(SaveError::StateHashMismatch { .. })
        ));
    }
}
