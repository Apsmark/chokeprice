// SPDX-License-Identifier: MPL-2.0
//! Atomic player command, event, and validation error contracts.

use core::fmt;

use serde::{Deserialize, Serialize};

use crate::types::{BuildingKind, PlayerId, Terrain, Tick, TilePos};

/// Player action submitted to `SimWorld::apply_command`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerCommand {
    PlaceBuilding { pos: TilePos, kind: BuildingKind },
    DemolishBuilding { pos: TilePos },
}

/// Deterministic domain event emitted upon successful command commitment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SimEvent {
    BuildingPlaced {
        tick: Tick,
        player_id: PlayerId,
        pos: TilePos,
        kind: BuildingKind,
        cost_milli: i64,
    },
    BuildingDemolished {
        tick: Tick,
        player_id: PlayerId,
        pos: TilePos,
        kind: BuildingKind,
        refund_milli: i64,
    },
}

/// Validation failure returned without mutating `SimWorld`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandError {
    StaleTick {
        expected: Tick,
        received: Tick,
    },
    OutOfBounds {
        pos: TilePos,
    },
    UnbuildableTerrain {
        pos: TilePos,
        terrain: Terrain,
    },
    NoResourceDeposit {
        pos: TilePos,
        terrain: Terrain,
    },
    TileOccupied {
        pos: TilePos,
    },
    TileEmpty {
        pos: TilePos,
    },
    InsufficientCredits {
        required_milli: i64,
        available_milli: i64,
    },
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleTick { .. } => write!(f, "Command tick out of sync"),
            Self::OutOfBounds { .. } => write!(f, "Out of bounds"),
            Self::UnbuildableTerrain { .. } => write!(f, "Unbuildable terrain"),
            Self::NoResourceDeposit { .. } => write!(f, "Extractor requires ore deposit"),
            Self::TileOccupied { .. } => write!(f, "Tile occupied"),
            Self::TileEmpty { .. } => write!(f, "Nothing to demolish"),
            Self::InsufficientCredits { .. } => write!(f, "Insufficient credits"),
        }
    }
}

impl std::error::Error for CommandError {}
