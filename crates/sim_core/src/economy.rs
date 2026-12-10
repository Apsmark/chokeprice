// SPDX-License-Identifier: MPL-2.0
//! Integer milli-unit economy constants for the vertical slice.

use crate::types::MILLI_UNIT;

/// Cost to build an `Extractor` (`100.000` credits).
pub const COST_EXTRACTOR_MILLI: i64 = 100 * MILLI_UNIT;
/// Cost to build a `Conduit` (`5.000` credits).
pub const COST_CONDUIT_MILLI: i64 = 5 * MILLI_UNIT;
/// Cost to build a `Processor` (`250.000` credits).
pub const COST_PROCESSOR_MILLI: i64 = 250 * MILLI_UNIT;
/// Cost to build an `ExportHub` (`400.000` credits).
pub const COST_EXPORT_HUB_MILLI: i64 = 400 * MILLI_UNIT;

/// Base ore extraction per 10 Hz tick at `1.000` density and `1.000` solar (`0.200` ore/tick).
pub const EXTRACTOR_BASE_RATE_MILLI: i64 = 200;
/// Maximum internal ore buffer per `Extractor` (`2.000` ore).
pub const EXTRACTOR_BUFFER_CAP_MILLI: i64 = 2 * MILLI_UNIT;

/// Base ore intake per 10 Hz tick per `Processor` at `1.000` solar (`0.200` ore/tick).
pub const PROCESSOR_BASE_INTAKE_MILLI: i64 = 200;
/// Units of raw ore required to smelt `1` unit of `RefinedAlloy`.
pub const ORE_PER_ALLOY: i64 = 2;

/// Export sale price per `1.000` `RefinedAlloy` (`15.000` credits).
pub const ALLOY_PRICE_MILLI: i64 = 15 * MILLI_UNIT;
