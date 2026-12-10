// SPDX-License-Identifier: MPL-2.0
//! Declarative mod manifests, validation rules, and deterministic mod-set hashing.

use core::fmt;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Maximum UTF-8 byte length allowed for a mod identifier.
pub const MAX_MOD_ID_LEN: usize = 64;
/// Maximum UTF-8 byte length allowed for a mod version triple.
pub const MAX_MOD_VERSION_LEN: usize = 32;

const MOD_SET_HASH_DOMAIN: &[u8] = b"chokeprice:mod_set:v1\0";

/// Declarative mod metadata parsed from a `mod.ron` manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub min_game_version: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
}

/// Compact canonical identity of an active mod stored in `.cpsave` headers and
/// hashed for multiplayer handshake verification.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ModStamp {
    pub id: String,
    pub version: String,
    pub content_hash: [u8; 32],
}

/// Errors produced while parsing or validating a [`ModManifest`].
#[derive(Debug)]
pub enum ModManifestError {
    Parse(ron::error::SpannedError),
    InvalidId(String),
    EmptyName,
    InvalidVersion(String),
    InvalidMinGameVersion(String),
    InvalidDependencyId(String),
    SelfDependency(String),
    DuplicateDependency(String),
}

impl fmt::Display for ModManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "failed to parse mod manifest RON: {err}"),
            Self::InvalidId(id) => write!(f, "invalid mod id '{id}'"),
            Self::EmptyName => write!(f, "mod name must not be empty"),
            Self::InvalidVersion(ver) => {
                write!(
                    f,
                    "invalid mod version '{ver}' (expected MAJOR.MINOR.PATCH)"
                )
            }
            Self::InvalidMinGameVersion(ver) => {
                write!(
                    f,
                    "invalid min_game_version '{ver}' (expected MAJOR.MINOR.PATCH)"
                )
            }
            Self::InvalidDependencyId(dep) => write!(f, "invalid mod dependency id '{dep}'"),
            Self::SelfDependency(id) => write!(f, "mod '{id}' cannot depend on itself"),
            Self::DuplicateDependency(dep) => write!(f, "duplicate mod dependency '{dep}'"),
        }
    }
}

impl std::error::Error for ModManifestError {}

impl ModManifest {
    /// Parse and validate a [`ModManifest`] from RON text.
    ///
    /// # Errors
    ///
    /// Returns [`ModManifestError::Parse`] if RON decoding fails, or the matching
    /// validation variant if [`Self::validate`] fails.
    pub fn from_ron_str(source: &str) -> Result<Self, ModManifestError> {
        let manifest: Self = ron::from_str(source).map_err(ModManifestError::Parse)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validate identifier format, non-empty name, semver triples, and dependency hygiene.
    ///
    /// # Errors
    ///
    /// Returns [`ModManifestError`] if `id`, `name`, `version`, `min_game_version`,
    /// or `dependencies` violate manifest invariants.
    pub fn validate(&self) -> Result<(), ModManifestError> {
        if !is_valid_mod_id(&self.id) {
            return Err(ModManifestError::InvalidId(self.id.clone()));
        }
        if self.name.trim().is_empty() {
            return Err(ModManifestError::EmptyName);
        }
        if !is_valid_semver_triple(&self.version) {
            return Err(ModManifestError::InvalidVersion(self.version.clone()));
        }
        if let Some(min_ver) = &self.min_game_version
            && !is_valid_semver_triple(min_ver)
        {
            return Err(ModManifestError::InvalidMinGameVersion(min_ver.clone()));
        }

        let mut seen = BTreeSet::new();
        for dep in &self.dependencies {
            if !is_valid_mod_id(dep) {
                return Err(ModManifestError::InvalidDependencyId(dep.clone()));
            }
            if dep == &self.id {
                return Err(ModManifestError::SelfDependency(dep.clone()));
            }
            if !seen.insert(dep.as_str()) {
                return Err(ModManifestError::DuplicateDependency(dep.clone()));
            }
        }

        Ok(())
    }

    /// Convert this manifest and its deterministic asset digest into a [`ModStamp`].
    #[must_use]
    pub fn to_stamp(&self, content_hash: [u8; 32]) -> ModStamp {
        ModStamp {
            id: self.id.clone(),
            version: self.version.clone(),
            content_hash,
        }
    }
}

/// Returns `true` when `id` is `1..=MAX_MOD_ID_LEN` ASCII bytes starting with `[a-z0-9]`
/// and containing only `[a-z0-9_-]`.
#[must_use]
pub fn is_valid_mod_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if bytes.len() > MAX_MOD_ID_LEN || !matches!(first, b'a'..=b'z' | b'0'..=b'9') {
        return false;
    }
    bytes
        .iter()
        .all(|&b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

/// Returns `true` when `version` is a canonical numeric `MAJOR.MINOR.PATCH` semver triple.
#[must_use]
pub fn is_valid_semver_triple(version: &str) -> bool {
    if version.is_empty() || version.len() > MAX_MOD_VERSION_LEN {
        return false;
    }
    let mut parts = version.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [major, minor, patch].into_iter().all(|seg| {
        !seg.is_empty()
            && (seg == "0" || !seg.starts_with('0'))
            && seg.bytes().all(|b| b.is_ascii_digit())
            && seg.parse::<u32>().is_ok()
    })
}

/// Compute a deterministic, order-independent `blake3` digest over an active mod set.
#[must_use]
pub fn compute_mod_set_hash(mods: &[ModStamp]) -> [u8; 32] {
    let mut sorted: Vec<&ModStamp> = mods.iter().collect();
    sorted.sort_by(|a, b| {
        (&a.id, &a.version, &a.content_hash).cmp(&(&b.id, &b.version, &b.content_hash))
    });

    let mut hasher = blake3::Hasher::new();
    hasher.update(MOD_SET_HASH_DOMAIN);
    let count = u64::try_from(sorted.len()).unwrap_or(u64::MAX);
    hasher.update(&count.to_le_bytes());

    for stamp in sorted {
        hash_length_prefixed(&mut hasher, stamp.id.as_bytes());
        hash_length_prefixed(&mut hasher, stamp.version.as_bytes());
        hasher.update(&stamp.content_hash);
    }

    *hasher.finalize().as_bytes()
}

/// Canonical `mod_set_hash` representing an unmodded (vanilla) simulation session.
#[must_use]
pub fn vanilla_mod_set_hash() -> [u8; 32] {
    compute_mod_set_hash(&[])
}

fn hash_length_prefixed(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    hasher.update(&len.to_le_bytes());
    hasher.update(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_stamp(id: &str, version: &str, seed: &[u8]) -> ModStamp {
        ModStamp {
            id: id.to_owned(),
            version: version.to_owned(),
            content_hash: *blake3::hash(seed).as_bytes(),
        }
    }

    #[test]
    fn valid_manifest_ron_parses_with_optional_defaults() {
        // Arrange
        let minimal_ron = r#"
            (
                id: "mars_high_yield",
                name: "Mars High Yield",
                version: "0.1.0",
            )
        "#;
        let full_ron = r#"
            (
                id: "deep_core-2",
                name: "Deep Core Drills",
                version: "1.2.3",
                author: "Apsmark Community",
                description: "Rebalances extractor throughput and alloy pricing.",
                min_game_version: Some("0.1.0"),
                dependencies: ["mars_high_yield"],
            )
        "#;

        // Act
        let minimal = ModManifest::from_ron_str(minimal_ron).expect("minimal manifest must parse");
        let full = ModManifest::from_ron_str(full_ron).expect("full manifest must parse");

        // Assert
        assert_eq!(minimal.id, "mars_high_yield");
        assert_eq!(minimal.author, "");
        assert_eq!(minimal.description, "");
        assert_eq!(minimal.min_game_version, None);
        assert!(minimal.dependencies.is_empty());

        assert_eq!(full.id, "deep_core-2");
        assert_eq!(full.min_game_version.as_deref(), Some("0.1.0"));
        assert_eq!(full.dependencies, vec!["mars_high_yield".to_owned()]);
        let hash = *blake3::hash(b"content").as_bytes();
        assert_eq!(
            full.to_stamp(hash),
            ModStamp {
                id: "deep_core-2".to_owned(),
                version: "1.2.3".to_owned(),
                content_hash: hash,
            }
        );
    }

    #[test]
    fn rejects_invalid_id_blank_name_bad_semver_self_and_duplicate_dependencies() {
        let base = ModManifest {
            id: "valid_mod".to_owned(),
            name: "Valid Mod".to_owned(),
            version: "0.1.0".to_owned(),
            author: String::new(),
            description: String::new(),
            min_game_version: None,
            dependencies: Vec::new(),
        };
        assert!(base.validate().is_ok());

        // Bad IDs (empty, uppercase, leading hyphen, path traversal, overlong)
        for bad_id in [
            "",
            "UpperCase",
            "-leading-dash",
            "_leading_underscore",
            "bad/path",
            "bad id",
            &"a".repeat(MAX_MOD_ID_LEN + 1),
        ] {
            let mut m = base.clone();
            m.id = bad_id.to_owned();
            assert!(
                matches!(m.validate(), Err(ModManifestError::InvalidId(_))),
                "expected InvalidId for '{bad_id}'"
            );
        }

        // Blank name
        let mut blank_name = base.clone();
        blank_name.name = "  \t\n ".to_owned();
        assert!(matches!(
            blank_name.validate(),
            Err(ModManifestError::EmptyName)
        ));

        // Bad versions (missing patch, leading zero, non-numeric, pre-release suffix)
        for bad_ver in ["1.0", "1.0.0.0", "01.0.0", "v1.0.0", "1.0.0-alpha", ""] {
            let mut m = base.clone();
            m.version = bad_ver.to_owned();
            assert!(
                matches!(m.validate(), Err(ModManifestError::InvalidVersion(_))),
                "expected InvalidVersion for '{bad_ver}'"
            );

            let mut min_v = base.clone();
            min_v.min_game_version = Some(bad_ver.to_owned());
            assert!(
                matches!(
                    min_v.validate(),
                    Err(ModManifestError::InvalidMinGameVersion(_))
                ),
                "expected InvalidMinGameVersion for '{bad_ver}'"
            );
        }

        // Invalid dependency ID
        let mut bad_dep = base.clone();
        bad_dep.dependencies = vec!["Bad_Dep".to_owned()];
        assert!(matches!(
            bad_dep.validate(),
            Err(ModManifestError::InvalidDependencyId(_))
        ));

        // Self dependency
        let mut self_dep = base.clone();
        self_dep.dependencies = vec!["valid_mod".to_owned()];
        assert!(matches!(
            self_dep.validate(),
            Err(ModManifestError::SelfDependency(_))
        ));

        // Duplicate dependency
        let mut dup_dep = base;
        dup_dep.dependencies = vec!["dep_a".to_owned(), "dep_a".to_owned()];
        assert!(matches!(
            dup_dep.validate(),
            Err(ModManifestError::DuplicateDependency(_))
        ));
    }

    #[test]
    fn compute_mod_set_hash_is_order_independent() {
        // Arrange
        let a = sample_stamp("alpha", "1.0.0", b"alpha-data");
        let b = sample_stamp("beta", "0.2.1", b"beta-data");
        let c = sample_stamp("gamma", "3.4.5", b"gamma-data");

        // Act
        let h1 = compute_mod_set_hash(&[a.clone(), b.clone(), c.clone()]);
        let h2 = compute_mod_set_hash(&[c.clone(), a.clone(), b.clone()]);
        let h3 = compute_mod_set_hash(&[b, c, a]);

        // Assert
        assert_eq!(h1, h2);
        assert_eq!(h2, h3);
    }

    #[test]
    fn compute_mod_set_hash_changes_when_id_version_or_content_hash_differs() {
        // Arrange
        let baseline = sample_stamp("core_mod", "1.0.0", b"payload-v1");
        let diff_id = sample_stamp("other_mod", "1.0.0", b"payload-v1");
        let diff_version = sample_stamp("core_mod", "1.0.1", b"payload-v1");
        let diff_content = sample_stamp("core_mod", "1.0.0", b"payload-v2");

        // Act
        let h_base = compute_mod_set_hash(&[baseline]);
        let h_id = compute_mod_set_hash(&[diff_id]);
        let h_ver = compute_mod_set_hash(&[diff_version]);
        let h_content = compute_mod_set_hash(&[diff_content]);

        // Assert
        assert_ne!(h_base, h_id);
        assert_ne!(h_base, h_ver);
        assert_ne!(h_base, h_content);
    }

    #[test]
    fn vanilla_mod_set_hash_is_deterministic_and_distinct_from_non_empty_set() {
        let v1 = vanilla_mod_set_hash();
        let v2 = compute_mod_set_hash(&[]);
        let non_empty = compute_mod_set_hash(&[sample_stamp("solo", "0.1.0", b"x")]);

        assert_eq!(v1, v2);
        assert_ne!(v1, non_empty);
    }
}
