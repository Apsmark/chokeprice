// SPDX-License-Identifier: MPL-2.0
//! Data-driven planet profile loading and validation.

use core::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Minimum allowed grid dimension along either axis.
pub const MIN_MAP_DIM: u32 = 1;
/// Maximum allowed grid dimension along either axis.
pub const MAX_MAP_DIM: u32 = 256;

/// Declarative planet parameters loaded from a RON profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanetProfile {
    pub id: String,
    pub name: String,
    pub seed: u64,
    pub width: u32,
    pub height: u32,
    pub iron_density_milli: i64,
    pub silicon_density_milli: i64,
    pub solar_efficiency_milli: i64,
    pub starting_credits_milli: i64,
}

/// Errors produced when loading or validating a `PlanetProfile`.
#[derive(Debug)]
pub enum ProfileError {
    Io(std::io::Error),
    Parse(ron::error::SpannedError),
    InvalidField(&'static str),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "failed to read planet profile: {err}"),
            Self::Parse(err) => write!(f, "failed to parse planet profile RON: {err}"),
            Self::InvalidField(field) => write!(f, "invalid planet profile field: {field}"),
        }
    }
}

impl std::error::Error for ProfileError {}

impl PlanetProfile {
    /// Parse and validate a planet profile from RON text.
    pub fn from_ron_str(source: &str) -> Result<Self, ProfileError> {
        let profile: Self = ron::from_str(source).map_err(ProfileError::Parse)?;
        profile.validate()?;
        Ok(profile)
    }

    /// Read, parse, and validate a planet profile from disk.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, ProfileError> {
        let source = std::fs::read_to_string(path).map_err(ProfileError::Io)?;
        Self::from_ron_str(&source)
    }

    /// Validate all structural and numeric invariants.
    pub fn validate(&self) -> Result<(), ProfileError> {
        if self.id.trim().is_empty() {
            return Err(ProfileError::InvalidField("id"));
        }
        if self.name.trim().is_empty() {
            return Err(ProfileError::InvalidField("name"));
        }
        if !(MIN_MAP_DIM..=MAX_MAP_DIM).contains(&self.width) {
            return Err(ProfileError::InvalidField("width"));
        }
        if !(MIN_MAP_DIM..=MAX_MAP_DIM).contains(&self.height) {
            return Err(ProfileError::InvalidField("height"));
        }
        if self.iron_density_milli < 0 {
            return Err(ProfileError::InvalidField("iron_density_milli"));
        }
        if self.silicon_density_milli < 0 {
            return Err(ProfileError::InvalidField("silicon_density_milli"));
        }
        if self.solar_efficiency_milli < 0 {
            return Err(ProfileError::InvalidField("solar_efficiency_milli"));
        }
        if self.starting_credits_milli < 0 {
            return Err(ProfileError::InvalidField("starting_credits_milli"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARS_PROTOTYPE_RON: &str = include_str!("../../../assets/planets/mars_prototype.ron");

    #[test]
    fn mars_prototype_ron_parses_cleanly() {
        let profile = PlanetProfile::from_ron_str(MARS_PROTOTYPE_RON)
            .expect("mars_prototype.ron must parse and validate");
        assert_eq!(profile.id, "mars_prototype");
        assert_eq!(profile.name, "Mars Prototype");
        assert_eq!(profile.seed, 3_288_334_337);
        assert_eq!(profile.width, 64);
        assert_eq!(profile.height, 64);
        assert_eq!(profile.iron_density_milli, 1_000);
        assert_eq!(profile.silicon_density_milli, 800);
        assert_eq!(profile.solar_efficiency_milli, 900);
        assert_eq!(profile.starting_credits_milli, 2_000_000);
    }

    #[test]
    fn rejects_invalid_dimensions_and_negative_values() {
        let base = PlanetProfile {
            id: "test".to_owned(),
            name: "Test Planet".to_owned(),
            seed: 42,
            width: 32,
            height: 32,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 1_000_000,
        };
        assert!(base.validate().is_ok());

        let mut zero_w = base.clone();
        zero_w.width = 0;
        assert!(matches!(
            zero_w.validate(),
            Err(ProfileError::InvalidField("width"))
        ));

        let mut huge_h = base.clone();
        huge_h.height = MAX_MAP_DIM + 1;
        assert!(matches!(
            huge_h.validate(),
            Err(ProfileError::InvalidField("height"))
        ));

        let mut blank_id = base.clone();
        blank_id.id = "   ".to_owned();
        assert!(matches!(
            blank_id.validate(),
            Err(ProfileError::InvalidField("id"))
        ));

        let mut blank_name = base.clone();
        blank_name.name = String::new();
        assert!(matches!(
            blank_name.validate(),
            Err(ProfileError::InvalidField("name"))
        ));

        let mut neg_iron = base.clone();
        neg_iron.iron_density_milli = -1;
        assert!(matches!(
            neg_iron.validate(),
            Err(ProfileError::InvalidField("iron_density_milli"))
        ));

        let mut neg_credits = base;
        neg_credits.starting_credits_milli = -100;
        assert!(matches!(
            neg_credits.validate(),
            Err(ProfileError::InvalidField("starting_credits_milli"))
        ));
    }
}
