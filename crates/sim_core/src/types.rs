// SPDX-License-Identifier: MPL-2.0
//! Core deterministic value types for Chokeprice simulation.

use serde::{Deserialize, Serialize};

use crate::economy::{
    COST_CONDUIT_MILLI, COST_EXPORT_HUB_MILLI, COST_EXTRACTOR_MILLI, COST_PROCESSOR_MILLI,
};

/// Fixed-point scale factor (`1_000 == 1.000` milli-unit).
pub const MILLI_UNIT: i64 = 1_000;

/// Fixed simulation tick rate (10 Hz).
pub const TICKS_PER_SECOND: u32 = 10;

/// Monotonic discrete simulation tick.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Tick(pub u32);

impl Tick {
    /// Advance to the next discrete tick without overflow wrap.
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Stable identifier for a player issuing commands into the shared company.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct PlayerId(pub u16);

/// Discrete tile grid coordinates with deterministic lexicographic ordering.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct TilePos {
    pub x: u32,
    pub y: u32,
}

impl TilePos {
    pub const fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }
}

/// Deterministic identifier for a connected building network (its minimum tile position).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NetworkId(pub TilePos);

/// Surface terrain classification for each map tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Terrain {
    MarsRegolith,
    IronSeam,
    SiliconVein,
    BasaltRidge,
}

impl Terrain {
    /// Whether structures may be constructed on this terrain tile.
    pub const fn is_buildable(self) -> bool {
        !matches!(self, Self::BasaltRidge)
    }

    /// Raw ore resource available on this tile, if any.
    pub const fn resource_kind(self) -> Option<ResourceKind> {
        match self {
            Self::IronSeam => Some(ResourceKind::IronOre),
            Self::SiliconVein => Some(ResourceKind::SiliconOre),
            Self::MarsRegolith | Self::BasaltRidge => None,
        }
    }

    /// Human-readable terrain label for presentation layers.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::MarsRegolith => "Mars Regolith",
            Self::IronSeam => "Iron Seam",
            Self::SiliconVein => "Silicon Vein",
            Self::BasaltRidge => "Basalt Ridge",
        }
    }
}

/// Constructible structure archetypes in the vertical slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BuildingKind {
    Extractor,
    Conduit,
    Processor,
    ExportHub,
}

impl BuildingKind {
    /// Construction cost in milli-credits.
    pub const fn build_cost_milli(self) -> i64 {
        match self {
            Self::Extractor => COST_EXTRACTOR_MILLI,
            Self::Conduit => COST_CONDUIT_MILLI,
            Self::Processor => COST_PROCESSOR_MILLI,
            Self::ExportHub => COST_EXPORT_HUB_MILLI,
        }
    }

    /// Demolish refund (50% of construction cost) in milli-credits.
    pub const fn demolish_refund_milli(self) -> i64 {
        self.build_cost_milli() / 2
    }

    /// Human-readable structure label for presentation layers.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Extractor => "Extractor",
            Self::Conduit => "Conduit",
            Self::Processor => "Processor",
            Self::ExportHub => "Export Hub",
        }
    }
}

/// Raw and refined commodity types routed through conduit networks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ResourceKind {
    IronOre,
    SiliconOre,
    RefinedAlloy,
}

/// Reason a production structure could not operate on the most recent simulation tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum StallReason {
    NoPowerOrLink,
    NoInput,
}

impl StallReason {
    /// Human-readable stall diagnostic label.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::NoPowerOrLink => "No link",
            Self::NoInput => "No input",
        }
    }
}

/// Authoritative building instance stored on a single tile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Building {
    pub kind: BuildingKind,
    pub placed_by: PlayerId,
    /// Buffered ore held by an `Extractor` or residual ore held by a `Processor` (milli-units).
    pub buffer_milli: i64,
    /// Stall reason recorded during the most recent simulation step, if any.
    pub stall: Option<StallReason>,
}

impl Building {
    pub const fn new(kind: BuildingKind, placed_by: PlayerId) -> Self {
        Self {
            kind,
            placed_by,
            buffer_milli: 0,
            stall: None,
        }
    }
}
