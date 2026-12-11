// SPDX-License-Identifier: MPL-2.0
//! Integer milli-unit economy constants and data-driven [`RulesetConfig`] overrides.

use core::fmt;

use serde::{Deserialize, Serialize};

use crate::types::{BuildingKind, MILLI_UNIT};

/// Cost to build an `Extractor` (`100.000` credits).
pub const COST_EXTRACTOR_MILLI: i64 = 100 * MILLI_UNIT;
/// Cost to build a `Conduit` (`5.000` credits).
pub const COST_CONDUIT_MILLI: i64 = 5 * MILLI_UNIT;
/// Cost to build a `Processor` (`250.000` credits).
pub const COST_PROCESSOR_MILLI: i64 = 250 * MILLI_UNIT;
/// Cost to build an `ExportHub` (`400.000` credits).
pub const COST_EXPORT_HUB_MILLI: i64 = 400 * MILLI_UNIT;
/// Default demolish refund fraction in milli-units (`500` == `50%`).
pub const DEFAULT_DEMOLISH_REFUND_RATIO_MILLI: i64 = 500;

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

/// Data-driven fixed-point economy parameters (`1_000 == 1.000` milli-units).
///
/// Annotated with `#[serde(default)]` so mods can override individual parameters in RON
/// while inheriting vanilla defaults for unspecified fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RulesetConfig {
    pub cost_extractor_milli: i64,
    pub cost_conduit_milli: i64,
    pub cost_processor_milli: i64,
    pub cost_export_hub_milli: i64,
    pub demolish_refund_ratio_milli: i64,
    pub extractor_base_rate_milli: i64,
    pub extractor_buffer_cap_milli: i64,
    pub processor_base_intake_milli: i64,
    pub ore_per_alloy: i64,
    pub alloy_price_milli: i64,
}

impl Default for RulesetConfig {
    fn default() -> Self {
        Self::vanilla()
    }
}

/// Partial fixed-point economy override parsed from a mod's `economy.ron` file.
///
/// Only specified `Some(...)` fields overwrite the target [`RulesetConfig`], allowing
/// multiple enabled mods to layer cleanly in deterministic load order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RulesetOverride {
    pub cost_extractor_milli: Option<i64>,
    pub cost_conduit_milli: Option<i64>,
    pub cost_processor_milli: Option<i64>,
    pub cost_export_hub_milli: Option<i64>,
    pub demolish_refund_ratio_milli: Option<i64>,
    pub extractor_base_rate_milli: Option<i64>,
    pub extractor_buffer_cap_milli: Option<i64>,
    pub processor_base_intake_milli: Option<i64>,
    pub ore_per_alloy: Option<i64>,
    pub alloy_price_milli: Option<i64>,
}

impl RulesetOverride {
    /// Parse a partial economy override from RON text without filling omitted fields with defaults.
    ///
    /// Supports both implicit `Some` syntax (`cost_conduit_milli: 2_500`) and explicit `Some(...)`.
    ///
    /// # Errors
    ///
    /// Returns [`RulesetError::Parse`] if RON decoding fails.
    pub fn from_ron_str(source: &str) -> Result<Self, RulesetError> {
        ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(source)
            .map_err(RulesetError::Parse)
    }
}

/// Errors produced when parsing or validating a [`RulesetConfig`].
#[derive(Debug)]
pub enum RulesetError {
    Parse(ron::error::SpannedError),
    InvalidField(&'static str),
}

impl fmt::Display for RulesetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "failed to parse ruleset RON: {err}"),
            Self::InvalidField(field) => write!(f, "invalid ruleset field: {field}"),
        }
    }
}

impl std::error::Error for RulesetError {}

impl RulesetConfig {
    /// Vanilla prototype economy ruleset backed by the `COST_*` and rate constants.
    #[must_use]
    pub const fn vanilla() -> Self {
        Self {
            cost_extractor_milli: COST_EXTRACTOR_MILLI,
            cost_conduit_milli: COST_CONDUIT_MILLI,
            cost_processor_milli: COST_PROCESSOR_MILLI,
            cost_export_hub_milli: COST_EXPORT_HUB_MILLI,
            demolish_refund_ratio_milli: DEFAULT_DEMOLISH_REFUND_RATIO_MILLI,
            extractor_base_rate_milli: EXTRACTOR_BASE_RATE_MILLI,
            extractor_buffer_cap_milli: EXTRACTOR_BUFFER_CAP_MILLI,
            processor_base_intake_milli: PROCESSOR_BASE_INTAKE_MILLI,
            ore_per_alloy: ORE_PER_ALLOY,
            alloy_price_milli: ALLOY_PRICE_MILLI,
        }
    }

    /// Parse and validate a [`RulesetConfig`] from RON text, merging unspecified fields
    /// from [`Self::vanilla`].
    ///
    /// # Errors
    ///
    /// Returns [`RulesetError::Parse`] if RON decoding fails, or [`RulesetError::InvalidField`]
    /// if any numeric invariant in [`Self::validate`] is violated.
    pub fn from_ron_str(source: &str) -> Result<Self, RulesetError> {
        let config: Self = ron::from_str(source).map_err(RulesetError::Parse)?;
        config.validate()?;
        Ok(config)
    }

    /// Atomically apply a [`RulesetOverride`] onto `self`, preserving unspecified fields and
    /// validating invariants before committing.
    ///
    /// # Errors
    ///
    /// Returns [`RulesetError::InvalidField`] without mutating `self` if the merged ruleset is invalid.
    pub fn apply_override(&mut self, patch: &RulesetOverride) -> Result<(), RulesetError> {
        let mut candidate = *self;
        if let Some(v) = patch.cost_extractor_milli {
            candidate.cost_extractor_milli = v;
        }
        if let Some(v) = patch.cost_conduit_milli {
            candidate.cost_conduit_milli = v;
        }
        if let Some(v) = patch.cost_processor_milli {
            candidate.cost_processor_milli = v;
        }
        if let Some(v) = patch.cost_export_hub_milli {
            candidate.cost_export_hub_milli = v;
        }
        if let Some(v) = patch.demolish_refund_ratio_milli {
            candidate.demolish_refund_ratio_milli = v;
        }
        if let Some(v) = patch.extractor_base_rate_milli {
            candidate.extractor_base_rate_milli = v;
        }
        if let Some(v) = patch.extractor_buffer_cap_milli {
            candidate.extractor_buffer_cap_milli = v;
        }
        if let Some(v) = patch.processor_base_intake_milli {
            candidate.processor_base_intake_milli = v;
        }
        if let Some(v) = patch.ore_per_alloy {
            candidate.ore_per_alloy = v;
        }
        if let Some(v) = patch.alloy_price_milli {
            candidate.alloy_price_milli = v;
        }
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }

    /// Validate all non-negativity, ratio, and divisor invariants.
    ///
    /// # Errors
    ///
    /// Returns [`RulesetError::InvalidField`] naming the first invalid field.
    pub const fn validate(&self) -> Result<(), RulesetError> {
        if self.cost_extractor_milli < 0 {
            return Err(RulesetError::InvalidField("cost_extractor_milli"));
        }
        if self.cost_conduit_milli < 0 {
            return Err(RulesetError::InvalidField("cost_conduit_milli"));
        }
        if self.cost_processor_milli < 0 {
            return Err(RulesetError::InvalidField("cost_processor_milli"));
        }
        if self.cost_export_hub_milli < 0 {
            return Err(RulesetError::InvalidField("cost_export_hub_milli"));
        }
        if self.demolish_refund_ratio_milli < 0 || self.demolish_refund_ratio_milli > MILLI_UNIT {
            return Err(RulesetError::InvalidField("demolish_refund_ratio_milli"));
        }
        if self.extractor_base_rate_milli < 0 {
            return Err(RulesetError::InvalidField("extractor_base_rate_milli"));
        }
        if self.extractor_buffer_cap_milli < 0 {
            return Err(RulesetError::InvalidField("extractor_buffer_cap_milli"));
        }
        if self.processor_base_intake_milli < 0 {
            return Err(RulesetError::InvalidField("processor_base_intake_milli"));
        }
        if self.ore_per_alloy < 1 {
            return Err(RulesetError::InvalidField("ore_per_alloy"));
        }
        if self.alloy_price_milli < 0 {
            return Err(RulesetError::InvalidField("alloy_price_milli"));
        }
        Ok(())
    }

    /// Construction cost in milli-credits for `kind`.
    #[must_use]
    pub const fn build_cost_milli(&self, kind: BuildingKind) -> i64 {
        match kind {
            BuildingKind::Extractor => self.cost_extractor_milli,
            BuildingKind::Conduit => self.cost_conduit_milli,
            BuildingKind::Processor => self.cost_processor_milli,
            BuildingKind::ExportHub => self.cost_export_hub_milli,
        }
    }

    /// Demolish refund in milli-credits for `kind` using `i128` fixed-point intermediate math.
    #[must_use]
    pub const fn demolish_refund_milli(&self, kind: BuildingKind) -> i64 {
        let cost = self.build_cost_milli(kind) as i128;
        let ratio = self.demolish_refund_ratio_milli as i128;
        let scaled = cost.saturating_mul(ratio) / (MILLI_UNIT as i128);
        if scaled > i64::MAX as i128 {
            i64::MAX
        } else if scaled < i64::MIN as i128 {
            i64::MIN
        } else {
            scaled as i64
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ruleset_matches_vanilla_constants_and_refunds() {
        // Arrange & Act
        let cfg = RulesetConfig::default();

        // Assert
        assert!(cfg.validate().is_ok());
        assert_eq!(
            cfg.build_cost_milli(BuildingKind::Extractor),
            COST_EXTRACTOR_MILLI
        );
        assert_eq!(
            cfg.build_cost_milli(BuildingKind::Conduit),
            COST_CONDUIT_MILLI
        );
        assert_eq!(
            cfg.build_cost_milli(BuildingKind::Processor),
            COST_PROCESSOR_MILLI
        );
        assert_eq!(
            cfg.build_cost_milli(BuildingKind::ExportHub),
            COST_EXPORT_HUB_MILLI
        );
        for kind in [
            BuildingKind::Extractor,
            BuildingKind::Conduit,
            BuildingKind::Processor,
            BuildingKind::ExportHub,
        ] {
            assert_eq!(
                cfg.demolish_refund_milli(kind),
                kind.demolish_refund_milli()
            );
        }
        assert_eq!(cfg.extractor_base_rate_milli, EXTRACTOR_BASE_RATE_MILLI);
        assert_eq!(cfg.extractor_buffer_cap_milli, EXTRACTOR_BUFFER_CAP_MILLI);
        assert_eq!(cfg.processor_base_intake_milli, PROCESSOR_BASE_INTAKE_MILLI);
        assert_eq!(cfg.ore_per_alloy, ORE_PER_ALLOY);
        assert_eq!(cfg.alloy_price_milli, ALLOY_PRICE_MILLI);
    }

    #[test]
    fn partial_ron_override_merges_with_vanilla_defaults() {
        // Arrange
        let ron = r#"
            (
                cost_conduit_milli: 2_500,
                alloy_price_milli: 25_000,
                demolish_refund_ratio_milli: 750,
            )
        "#;

        // Act
        let cfg = RulesetConfig::from_ron_str(ron).expect("partial RON ruleset must parse");

        // Assert
        assert_eq!(cfg.cost_conduit_milli, 2_500);
        assert_eq!(cfg.alloy_price_milli, 25_000);
        assert_eq!(cfg.demolish_refund_ratio_milli, 750);
        assert_eq!(cfg.cost_extractor_milli, COST_EXTRACTOR_MILLI);
        assert_eq!(cfg.ore_per_alloy, ORE_PER_ALLOY);
        assert_eq!(cfg.demolish_refund_milli(BuildingKind::Extractor), 75_000);
    }

    #[test]
    fn validate_rejects_zero_ore_per_alloy_negative_values_and_excess_refund_ratio() {
        let base = RulesetConfig::default();

        let mut zero_ratio = base;
        zero_ratio.ore_per_alloy = 0;
        assert!(matches!(
            zero_ratio.validate(),
            Err(RulesetError::InvalidField("ore_per_alloy"))
        ));

        let mut neg_cost = base;
        neg_cost.cost_processor_milli = -1;
        assert!(matches!(
            neg_cost.validate(),
            Err(RulesetError::InvalidField("cost_processor_milli"))
        ));

        let mut over_refund = base;
        over_refund.demolish_refund_ratio_milli = MILLI_UNIT + 1;
        assert!(matches!(
            over_refund.validate(),
            Err(RulesetError::InvalidField("demolish_refund_ratio_milli"))
        ));

        let mut neg_price = base;
        neg_price.alloy_price_milli = -500;
        assert!(matches!(
            neg_price.validate(),
            Err(RulesetError::InvalidField("alloy_price_milli"))
        ));
    }

    #[test]
    fn layered_overrides_preserve_earlier_fields_and_latest_wins() {
        let mut cfg = RulesetConfig::vanilla();
        let mod_a = RulesetOverride::from_ron_str(
            r#"(
                cost_conduit_milli: 2_500,
                alloy_price_milli: 20_000,
            )"#,
        )
        .expect("mod A override parses");
        let mod_b = RulesetOverride::from_ron_str(
            r#"(
                alloy_price_milli: 32_000,
                ore_per_alloy: 3,
            )"#,
        )
        .expect("mod B override parses");

        cfg.apply_override(&mod_a).expect("apply mod A");
        cfg.apply_override(&mod_b).expect("apply mod B");

        assert_eq!(cfg.cost_conduit_milli, 2_500);
        assert_eq!(cfg.alloy_price_milli, 32_000);
        assert_eq!(cfg.ore_per_alloy, 3);
        assert_eq!(cfg.cost_extractor_milli, COST_EXTRACTOR_MILLI);

        // Invalid override leaves `cfg` unchanged.
        let snapshot = cfg;
        let bad = RulesetOverride::from_ron_str("(ore_per_alloy: 0)").expect("bad override parses");
        assert!(matches!(
            cfg.apply_override(&bad),
            Err(RulesetError::InvalidField("ore_per_alloy"))
        ));
        assert_eq!(cfg, snapshot);
    }
}
