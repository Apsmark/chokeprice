// SPDX-License-Identifier: MPL-2.0
//! Mod directory discovery, manifest & dependency validation, load-order persistence, and RON data-pack merging.

use core::fmt;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use sim_core::{
    ModManifest, ModStamp, PlanetProfile, RulesetConfig, RulesetOverride, compute_mod_set_hash,
    is_valid_semver_triple, vanilla_mod_set_hash,
};

use crate::paths::UserDirs;
use crate::save_io::{SaveIoError, write_file_atomic};
use crate::ui::{AssetsRootDir, UiTheme, UiThemeOverride};

/// Current schema version for `<config_dir>/chokeprice/mods_enabled.ron`.
pub const MODS_ENABLED_SCHEMA_VERSION: u32 = 1;

const MOD_CONTENT_HASH_DOMAIN: &[u8] = b"chokeprice:mod_content:v1\0";

/// Optional override directory for mod discovery (used in tests and custom launchers).
#[derive(Resource, Debug, Clone)]
pub struct ModsRootDir(pub PathBuf);

/// Optional development workspace `./mods/` directory scanned alongside `UserDirs::mods_dir`.
#[derive(Resource, Debug, Clone, Default)]
pub struct DevModsDir(pub Option<PathBuf>);

/// Persisted list of enabled mod IDs in deterministic load order (`mods_enabled.ron`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnabledModsConfig {
    pub schema_version: u32,
    pub enabled: Vec<String>,
}

impl Default for EnabledModsConfig {
    fn default() -> Self {
        Self {
            schema_version: MODS_ENABLED_SCHEMA_VERSION,
            enabled: Vec::new(),
        }
    }
}

impl EnabledModsConfig {
    /// Load `mods_enabled.ron` or return defaults with an optional non-blocking warning.
    #[must_use]
    pub fn load_or_default(path: &Path) -> (Self, Option<String>) {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == ErrorKind::NotFound => return (Self::default(), None),
            Err(err) => {
                let msg = format!(
                    "Failed to read {} ({err}); starting with vanilla mods",
                    path.display()
                );
                warn!("{msg}");
                return (Self::default(), Some(msg));
            }
        };

        let parsed: Self = match ron::from_str(&raw) {
            Ok(cfg) => cfg,
            Err(err) => {
                let msg = format!(
                    "Malformed mods_enabled.ron at {} ({err}); starting with vanilla mods",
                    path.display()
                );
                warn!("{msg}");
                return (Self::default(), Some(msg));
            }
        };

        if parsed.schema_version != MODS_ENABLED_SCHEMA_VERSION {
            let msg = format!(
                "Unsupported mods_enabled.ron schema_version {} at {}; starting with vanilla mods",
                parsed.schema_version,
                path.display()
            );
            warn!("{msg}");
            return (Self::default(), Some(msg));
        }

        (parsed, None)
    }

    /// Persist enabled mod IDs atomically to `path` as pretty RON.
    ///
    /// # Errors
    ///
    /// Returns [`SaveIoError`] if RON serialization or atomic file replacement fails.
    pub fn persist(&self, path: &Path) -> Result<(), SaveIoError> {
        let pretty = ron::ser::PrettyConfig::new()
            .depth_limit(4)
            .separate_tuple_members(true)
            .enumerate_arrays(false);
        let text = ron::ser::to_string_pretty(self, pretty).map_err(|err| SaveIoError::Io {
            op: "serialize mods_enabled.ron",
            path: path.to_path_buf(),
            source: std::io::Error::other(err.to_string()),
        })?;
        write_file_atomic(path, text.as_bytes())
    }
}

/// Validation status for a discovered mod folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModValidationStatus {
    Valid,
    Invalid(String),
}

impl ModValidationStatus {
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        matches!(self, Self::Valid)
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Valid => None,
            Self::Invalid(msg) => Some(msg.as_str()),
        }
    }
}

impl fmt::Display for ModValidationStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Valid => f.write_str("Valid"),
            Self::Invalid(msg) => write!(f, "Invalid: {msg}"),
        }
    }
}

/// Metadata and validation outcome for a single `<mods>/<folder>/` directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredMod {
    pub folder_name: String,
    pub manifest: Option<ModManifest>,
    pub dir: PathBuf,
    pub source_label: &'static str,
    pub content_hash: [u8; 32],
    pub status: ModValidationStatus,
}

impl DiscoveredMod {
    /// Canonical mod ID when `mod.ron` parsed into a [`ModManifest`].
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.manifest.as_ref().map(|m| m.id.as_str())
    }

    /// Displayable ID falling back to folder name when manifest parsing failed.
    #[must_use]
    pub fn display_id(&self) -> &str {
        self.id().unwrap_or(self.folder_name.as_str())
    }

    /// Displayable human title falling back to folder name when manifest parsing failed.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|m| m.name.as_str())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(self.folder_name.as_str())
    }

    /// Declared version string or `"?"` when unavailable.
    #[must_use]
    pub fn version(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|m| m.version.as_str())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("?")
    }

    /// Whether this mod passed manifest, version, data-pack, and dependency validation.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.status.is_valid()
    }

    /// Build a [`ModStamp`] if and only if this mod is valid.
    #[must_use]
    pub fn to_stamp(&self) -> Option<ModStamp> {
        if !self.is_valid() {
            return None;
        }
        self.manifest
            .as_ref()
            .map(|m| m.to_stamp(self.content_hash))
    }
}

/// Merged output produced by layering all active enabled mods in load order.
#[derive(Clone, Debug)]
pub struct MergedModPacks {
    pub active_stamps: Vec<ModStamp>,
    pub mod_set_hash: [u8; 32],
    pub planet_dirs: Vec<(String, PathBuf)>,
    pub ruleset: RulesetConfig,
    pub theme: UiTheme,
}

/// Runtime registry of discovered mods, applied load order, active hash, and layered data packs.
#[derive(Resource, Clone, Debug)]
pub struct ModRegistry {
    discovered: Vec<DiscoveredMod>,
    enabled_order: Vec<String>,
    active_stamps: Vec<ModStamp>,
    mod_set_hash: [u8; 32],
    merged_ruleset: RulesetConfig,
    merged_planet_dirs: Vec<(String, PathBuf)>,
    last_warnings: Vec<String>,
}

impl Default for ModRegistry {
    fn default() -> Self {
        Self {
            discovered: Vec::new(),
            enabled_order: Vec::new(),
            active_stamps: Vec::new(),
            mod_set_hash: vanilla_mod_set_hash(),
            merged_ruleset: RulesetConfig::vanilla(),
            merged_planet_dirs: Vec::new(),
            last_warnings: Vec::new(),
        }
    }
}

impl ModRegistry {
    /// Discover mods from `mod_roots`, load `enabled_file`, validate enabled dependencies, and
    /// merge data packs cleanly without panicking on broken mods or malformed configs.
    #[must_use]
    pub fn load_from_dirs(
        assets_dir: &Path,
        mod_roots: &[(&'static str, PathBuf)],
        enabled_file: Option<&Path>,
    ) -> (Self, UiTheme) {
        let mut warnings = Vec::new();
        let (enabled_cfg, cfg_warning) = match enabled_file {
            Some(path) => EnabledModsConfig::load_or_default(path),
            None => (EnabledModsConfig::default(), None),
        };
        if let Some(msg) = cfg_warning {
            warnings.push(msg);
        }

        let discovered = scan_mod_roots(mod_roots, env!("CARGO_PKG_VERSION"));
        let (enabled_order, filter_warnings) =
            filter_usable_enabled_order(&discovered, &enabled_cfg.enabled);
        warnings.extend(filter_warnings);

        let merged = merge_enabled_data_packs(assets_dir, &discovered, &enabled_order);
        let ordered_discovered = order_discovered_mods(discovered, &enabled_order);

        let registry = Self {
            discovered: ordered_discovered,
            enabled_order,
            active_stamps: merged.active_stamps,
            mod_set_hash: merged.mod_set_hash,
            merged_ruleset: merged.ruleset,
            merged_planet_dirs: merged.planet_dirs,
            last_warnings: warnings,
        };
        (registry, merged.theme)
    }

    /// Re-scan `mod_roots` from disk while preserving still-valid enabled mods in load order.
    pub fn rescan(&mut self, assets_dir: &Path, mod_roots: &[(&'static str, PathBuf)]) -> UiTheme {
        let discovered = scan_mod_roots(mod_roots, env!("CARGO_PKG_VERSION"));
        let (enabled_order, warnings) =
            filter_usable_enabled_order(&discovered, &self.enabled_order);
        let merged = merge_enabled_data_packs(assets_dir, &discovered, &enabled_order);

        self.discovered = order_discovered_mods(discovered, &enabled_order);
        self.enabled_order = enabled_order;
        self.active_stamps = merged.active_stamps;
        self.mod_set_hash = merged.mod_set_hash;
        self.merged_ruleset = merged.ruleset;
        self.merged_planet_dirs = merged.planet_dirs;
        self.last_warnings = warnings;
        merged.theme
    }

    /// Validate a user-edited enabled load order, merge data packs, persist `mods_enabled.ron`,
    /// and commit to `self` atomically.
    ///
    /// # Errors
    ///
    /// Returns a human-readable error message without mutating `self` or disk state if an
    /// invalid mod is enabled, a required dependency is disabled, or data-pack layering fails.
    pub fn apply_selection(
        &mut self,
        candidate_order: Vec<String>,
        assets_dir: &Path,
        enabled_file: Option<&Path>,
    ) -> Result<UiTheme, String> {
        let validated_order = validate_enabled_order(&self.discovered, &candidate_order)?;
        let merged = try_merge_enabled_data_packs(assets_dir, &self.discovered, &validated_order)?;

        if let Some(path) = enabled_file {
            let cfg = EnabledModsConfig {
                schema_version: MODS_ENABLED_SCHEMA_VERSION,
                enabled: validated_order.clone(),
            };
            cfg.persist(path)
                .map_err(|err| format!("Failed to save {}: {err}", path.display()))?;
        }

        self.enabled_order = validated_order;
        self.active_stamps = merged.active_stamps;
        self.mod_set_hash = merged.mod_set_hash;
        self.merged_ruleset = merged.ruleset;
        self.merged_planet_dirs = merged.planet_dirs;
        self.discovered =
            order_discovered_mods(core::mem::take(&mut self.discovered), &self.enabled_order);
        self.last_warnings.clear();

        Ok(merged.theme)
    }

    #[must_use]
    pub fn discovered(&self) -> &[DiscoveredMod] {
        &self.discovered
    }

    #[must_use]
    pub fn enabled_order(&self) -> &[String] {
        &self.enabled_order
    }

    #[must_use]
    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled_order.iter().any(|entry| entry == id)
    }

    #[must_use]
    pub fn active_stamps(&self) -> &[ModStamp] {
        &self.active_stamps
    }

    #[must_use]
    pub const fn mod_set_hash(&self) -> [u8; 32] {
        self.mod_set_hash
    }

    #[must_use]
    pub const fn merged_ruleset(&self) -> RulesetConfig {
        self.merged_ruleset
    }

    #[must_use]
    pub fn planet_dirs(&self) -> Vec<(&str, PathBuf)> {
        self.merged_planet_dirs
            .iter()
            .map(|(id, path)| (id.as_str(), path.clone()))
            .collect()
    }

    #[must_use]
    pub fn last_warnings(&self) -> &[String] {
        &self.last_warnings
    }
}

/// Plugin initializing [`ModRegistry`] (when not pre-inserted by `main`) and syncing initial theme overrides.
pub struct ModPlugin;

impl Plugin for ModPlugin {
    fn build(&self, app: &mut App) {
        if app.world().get_resource::<ModRegistry>().is_some() {
            return;
        }

        let assets_dir = app
            .world()
            .get_resource::<AssetsRootDir>()
            .map_or_else(|| PathBuf::from("assets"), |res| res.0.clone());
        let roots = resolve_mod_roots(
            app.world().get_resource::<ModsRootDir>(),
            app.world().get_resource::<UserDirs>(),
            app.world().get_resource::<DevModsDir>(),
        );
        let enabled_file = app
            .world()
            .get_resource::<UserDirs>()
            .map(UserDirs::mods_enabled_file);

        let (registry, theme) =
            ModRegistry::load_from_dirs(&assets_dir, &roots, enabled_file.as_deref());
        app.insert_resource(registry);
        if app.world().get_resource::<UiTheme>().is_some() {
            app.insert_resource(theme);
        }
    }
}

/// Resolve the optional workspace `./mods/` directory relative to `assets_dir` or CWD.
#[must_use]
pub fn resolve_workspace_dev_mods_dir(assets_dir: &Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(parent) = assets_dir.parent()
        && !parent.as_os_str().is_empty()
    {
        candidates.push(parent.join("mods"));
    }
    candidates.push(PathBuf::from("mods"));
    candidates.into_iter().find(|path| path.is_dir())
}

/// Resolve ordered mod scan roots.
///
/// When [`ModsRootDir`] is explicitly installed (e.g. in tests), only that directory is scanned
/// so ambient user or workspace mods cannot pollute isolated test expectations.
#[must_use]
pub fn resolve_mod_roots(
    mods_root: Option<&ModsRootDir>,
    user_dirs: Option<&UserDirs>,
    dev_mods_dir: Option<&DevModsDir>,
) -> Vec<(&'static str, PathBuf)> {
    if let Some(override_root) = mods_root {
        return vec![("mods", override_root.0.clone())];
    }

    let mut roots = Vec::new();
    if let Some(dirs) = user_dirs {
        roots.push(("user", dirs.mods_dir.clone()));
    }
    if let Some(dev_dir) = dev_mods_dir.and_then(|d| d.0.as_ref()) {
        roots.push(("dev", dev_dir.clone()));
    }
    roots
}

/// Resolve the active `mods_enabled.ron` path from [`UserDirs`] (if available).
#[must_use]
pub fn resolve_mods_enabled_file(user_dirs: Option<&UserDirs>) -> Option<PathBuf> {
    user_dirs.map(UserDirs::mods_enabled_file)
}

/// Compute a deterministic `blake3` digest over every regular file inside `mod_dir`.
///
/// Files are sorted by normalized POSIX relative path so filesystem enumeration order never
/// influences `content_hash`.
///
/// # Errors
///
/// Returns [`std::io::Error`] if directory traversal or file reads fail.
pub fn compute_mod_dir_content_hash(mod_dir: &Path) -> std::io::Result<[u8; 32]> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    collect_mod_files_recursive(mod_dir, mod_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = blake3::Hasher::new();
    hasher.update(MOD_CONTENT_HASH_DOMAIN);
    let count = u64::try_from(files.len()).unwrap_or(u64::MAX);
    hasher.update(&count.to_le_bytes());

    for (rel_path, abs_path) in files {
        let rel_bytes = rel_path.as_bytes();
        let rel_len = u64::try_from(rel_bytes.len()).unwrap_or(u64::MAX);
        hasher.update(&rel_len.to_le_bytes());
        hasher.update(rel_bytes);

        let contents = fs::read(&abs_path)?;
        let content_len = u64::try_from(contents.len()).unwrap_or(u64::MAX);
        hasher.update(&content_len.to_le_bytes());
        hasher.update(&contents);
    }

    Ok(*hasher.finalize().as_bytes())
}

fn collect_mod_files_recursive(
    base_dir: &Path,
    current_dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(current_dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_mod_files_recursive(base_dir, &path, out)?;
        } else if file_type.is_file() {
            let rel = path.strip_prefix(base_dir).unwrap_or(&path);
            let rel_str = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel_str, path));
        }
    }
    Ok(())
}

/// Scan mod root directories, validate manifests/data packs, and detect missing or circular dependencies.
#[must_use]
pub fn scan_mod_roots(
    mod_roots: &[(&'static str, PathBuf)],
    current_game_version: &str,
) -> Vec<DiscoveredMod> {
    let mut discovered: Vec<DiscoveredMod> = Vec::new();
    let mut first_seen_by_id: BTreeMap<String, usize> = BTreeMap::new();

    for &(source_label, ref root_dir) in mod_roots {
        let Ok(entries) = fs::read_dir(root_dir) else {
            continue;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.starts_with('.'))
            })
            .collect();
        subdirs.sort();

        for mod_dir in subdirs {
            let folder_name = mod_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown")
                .to_owned();

            let entry = inspect_single_mod_dir(
                &mod_dir,
                folder_name,
                source_label,
                current_game_version,
                &mut first_seen_by_id,
                discovered.len(),
            );
            discovered.push(entry);
        }
    }

    validate_dependency_graph(&mut discovered);
    discovered
}

fn inspect_single_mod_dir(
    mod_dir: &Path,
    folder_name: String,
    source_label: &'static str,
    current_game_version: &str,
    first_seen_by_id: &mut BTreeMap<String, usize>,
    next_index: usize,
) -> DiscoveredMod {
    let content_hash = compute_mod_dir_content_hash(mod_dir).unwrap_or([0u8; 32]);
    let manifest_path = mod_dir.join("mod.ron");

    let raw_manifest = match fs::read_to_string(&manifest_path) {
        Ok(raw) => raw,
        Err(err) => {
            return DiscoveredMod {
                folder_name,
                manifest: None,
                dir: mod_dir.to_path_buf(),
                source_label,
                content_hash,
                status: ModValidationStatus::Invalid(format!("missing/unreadable mod.ron: {err}")),
            };
        }
    };

    let parsed_preview = ron::from_str::<ModManifest>(&raw_manifest).ok();
    let manifest = match ModManifest::from_ron_str(&raw_manifest) {
        Ok(manifest) => manifest,
        Err(err) => {
            return DiscoveredMod {
                folder_name,
                manifest: parsed_preview,
                dir: mod_dir.to_path_buf(),
                source_label,
                content_hash,
                status: ModValidationStatus::Invalid(err.to_string()),
            };
        }
    };

    if let Some(&first_idx) = first_seen_by_id.get(&manifest.id) {
        let _ = first_idx;
        return DiscoveredMod {
            folder_name,
            manifest: Some(manifest.clone()),
            dir: mod_dir.to_path_buf(),
            source_label,
            content_hash,
            status: ModValidationStatus::Invalid(format!(
                "duplicate mod id '{}' (already discovered)",
                manifest.id
            )),
        };
    }
    first_seen_by_id.insert(manifest.id.clone(), next_index);

    if let Err(err) =
        check_min_game_version(manifest.min_game_version.as_deref(), current_game_version)
    {
        return DiscoveredMod {
            folder_name,
            manifest: Some(manifest),
            dir: mod_dir.to_path_buf(),
            source_label,
            content_hash,
            status: ModValidationStatus::Invalid(err),
        };
    }

    if let Err(err) = validate_mod_data_pack_files(mod_dir) {
        return DiscoveredMod {
            folder_name,
            manifest: Some(manifest),
            dir: mod_dir.to_path_buf(),
            source_label,
            content_hash,
            status: ModValidationStatus::Invalid(err),
        };
    }

    DiscoveredMod {
        folder_name,
        manifest: Some(manifest),
        dir: mod_dir.to_path_buf(),
        source_label,
        content_hash,
        status: ModValidationStatus::Valid,
    }
}

fn parse_semver_triple(version: &str) -> Option<(u32, u32, u32)> {
    if !is_valid_semver_triple(version) {
        return None;
    }
    let mut parts = version.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = parts.next()?.parse::<u32>().ok()?;
    Some((major, minor, patch))
}

fn check_min_game_version(min_ver: Option<&str>, current_game_version: &str) -> Result<(), String> {
    let Some(required_str) = min_ver else {
        return Ok(());
    };
    let Some(required) = parse_semver_triple(required_str) else {
        return Err(format!("invalid min_game_version '{required_str}'"));
    };
    let current = parse_semver_triple(current_game_version).unwrap_or((0, 0, 0));
    if current < required {
        return Err(format!(
            "requires game v{required_str}+ (running v{current_game_version})"
        ));
    }
    Ok(())
}

fn validate_mod_data_pack_files(mod_dir: &Path) -> Result<(), String> {
    let economy_path = mod_dir.join("economy.ron");
    if economy_path.is_file() {
        let raw = fs::read_to_string(&economy_path)
            .map_err(|err| format!("unreadable economy.ron: {err}"))?;
        let patch = RulesetOverride::from_ron_str(&raw)
            .map_err(|err| format!("invalid economy.ron: {err}"))?;
        let mut probe = RulesetConfig::vanilla();
        probe
            .apply_override(&patch)
            .map_err(|err| format!("invalid economy.ron: {err}"))?;
    }

    let theme_path = mod_dir.join("ui").join("theme.ron");
    if theme_path.is_file() {
        let raw = fs::read_to_string(&theme_path)
            .map_err(|err| format!("unreadable ui/theme.ron: {err}"))?;
        let patch = UiThemeOverride::from_ron_str(&raw)
            .map_err(|err| format!("invalid ui/theme.ron: {err}"))?;
        let mut probe = UiTheme::default();
        probe
            .apply_override(&patch)
            .map_err(|err| format!("invalid ui/theme.ron: {err}"))?;
    }

    let planets_dir = mod_dir.join("planets");
    if planets_dir.is_dir() {
        let entries = fs::read_dir(&planets_dir)
            .map_err(|err| format!("unreadable planets/ directory: {err}"))?;
        let mut ron_files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("ron"))
            .collect();
        ron_files.sort();
        for planet_path in ron_files {
            PlanetProfile::load_from_path(&planet_path).map_err(|err| {
                let name = planet_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("planet.ron");
                format!("invalid planets/{name}: {err}")
            })?;
        }
    }

    Ok(())
}

fn validate_dependency_graph(discovered: &mut [DiscoveredMod]) {
    // 1. Propagate missing or invalid dependency failures to fixed point.
    loop {
        let valid_ids: BTreeSet<String> = discovered
            .iter()
            .filter(|m| m.is_valid())
            .filter_map(|m| m.id().map(ToOwned::to_owned))
            .collect();

        let mut changed = false;
        for entry in discovered.iter_mut() {
            if !entry.is_valid() {
                continue;
            }
            let Some(ref manifest) = entry.manifest else {
                continue;
            };
            if let Some(missing) = manifest
                .dependencies
                .iter()
                .find(|dep| !valid_ids.contains(dep.as_str()))
            {
                entry.status = ModValidationStatus::Invalid(format!(
                    "missing or invalid dependency '{missing}'"
                ));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // 2. Detect dependency cycles across remaining valid mods using deterministic DFS.
    let mut deps_by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in discovered.iter() {
        if entry.is_valid()
            && let Some(ref manifest) = entry.manifest
        {
            deps_by_id.insert(manifest.id.clone(), manifest.dependencies.clone());
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum VisitState {
        Visiting,
        Clean,
        Cyclic,
    }

    fn dfs(
        id: &str,
        deps_by_id: &BTreeMap<String, Vec<String>>,
        states: &mut BTreeMap<String, VisitState>,
    ) -> bool {
        match states.get(id).copied() {
            Some(VisitState::Visiting) => return true,
            Some(VisitState::Cyclic) => return true,
            Some(VisitState::Clean) => return false,
            None => {}
        }

        states.insert(id.to_owned(), VisitState::Visiting);
        let mut has_cycle = false;
        if let Some(deps) = deps_by_id.get(id) {
            for dep in deps {
                if dfs(dep, deps_by_id, states) {
                    has_cycle = true;
                }
            }
        }
        states.insert(
            id.to_owned(),
            if has_cycle {
                VisitState::Cyclic
            } else {
                VisitState::Clean
            },
        );
        has_cycle
    }

    let mut states: BTreeMap<String, VisitState> = BTreeMap::new();
    let ids: Vec<String> = deps_by_id.keys().cloned().collect();
    for id in ids {
        dfs(&id, &deps_by_id, &mut states);
    }

    for entry in discovered.iter_mut() {
        if !entry.is_valid() {
            continue;
        }
        if let Some(id) = entry.id()
            && states.get(id).copied() == Some(VisitState::Cyclic)
        {
            entry.status =
                ModValidationStatus::Invalid(format!("circular dependency involving '{id}'"));
        }
    }
}

fn filter_usable_enabled_order(
    discovered: &[DiscoveredMod],
    configured: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut by_id: BTreeMap<&str, &DiscoveredMod> = BTreeMap::new();
    for entry in discovered {
        if entry.is_valid()
            && let Some(id) = entry.id()
        {
            by_id.insert(id, entry);
        }
    }

    let mut warnings = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for id in configured {
        if !seen.insert(id.clone()) {
            continue;
        }
        if by_id.contains_key(id.as_str()) {
            kept.push(id.clone());
        } else {
            let msg = format!("Disabled missing or invalid mod '{id}' from load order");
            warn!("{msg}");
            warnings.push(msg);
        }
    }

    // Prune any enabled mod whose dependency is not also enabled.
    loop {
        let active_set: BTreeSet<String> = kept.iter().cloned().collect();
        let mut removed = Vec::new();
        kept.retain(|id| {
            let Some(entry) = by_id.get(id.as_str()) else {
                return false;
            };
            let Some(ref manifest) = entry.manifest else {
                return false;
            };
            if let Some(missing_dep) = manifest
                .dependencies
                .iter()
                .find(|dep| !active_set.contains(dep.as_str()))
            {
                removed.push((id.clone(), missing_dep.clone()));
                false
            } else {
                true
            }
        });
        if removed.is_empty() {
            break;
        }
        for (id, dep) in removed {
            let msg = format!("Disabled mod '{id}' because dependency '{dep}' is not enabled");
            warn!("{msg}");
            warnings.push(msg);
        }
    }

    (kept, warnings)
}

/// Validate a candidate list of enabled mod IDs against `discovered` manifests and dependencies.
///
/// # Errors
///
/// Returns a descriptive error string if any enabled ID is missing, invalid, or lacks an enabled
/// dependency.
pub fn validate_enabled_order(
    discovered: &[DiscoveredMod],
    candidate_order: &[String],
) -> Result<Vec<String>, String> {
    let mut by_id: BTreeMap<&str, &DiscoveredMod> = BTreeMap::new();
    for entry in discovered {
        if let Some(id) = entry.id() {
            by_id.entry(id).or_insert(entry);
        }
    }

    let mut deduped = Vec::new();
    let mut seen = BTreeSet::new();
    for id in candidate_order {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(entry) = by_id.get(id.as_str()) else {
            return Err(format!("Unknown mod '{id}'"));
        };
        if let Some(err) = entry.status.error() {
            return Err(format!("Cannot enable broken mod '{id}': {err}"));
        }
        deduped.push(id.clone());
    }

    let enabled_set: BTreeSet<&str> = deduped.iter().map(String::as_str).collect();
    for id in &deduped {
        let Some(entry) = by_id.get(id.as_str()) else {
            continue;
        };
        if let Some(ref manifest) = entry.manifest {
            for dep in &manifest.dependencies {
                if !enabled_set.contains(dep.as_str()) {
                    return Err(format!(
                        "Mod '{id}' requires dependency '{dep}' to be enabled"
                    ));
                }
            }
        }
    }

    Ok(deduped)
}

fn order_discovered_mods(
    discovered: Vec<DiscoveredMod>,
    enabled_order: &[String],
) -> Vec<DiscoveredMod> {
    let rank_by_id: BTreeMap<&str, usize> = enabled_order
        .iter()
        .enumerate()
        .map(|(idx, id)| (id.as_str(), idx))
        .collect();

    let mut ordered = discovered;
    ordered.sort_by(|a, b| {
        let a_rank = a.id().and_then(|id| rank_by_id.get(id).copied());
        let b_rank = b.id().and_then(|id| rank_by_id.get(id).copied());
        match (a_rank, b_rank) {
            (Some(ra), Some(rb)) => ra.cmp(&rb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b
                .is_valid()
                .cmp(&a.is_valid())
                .then_with(|| a.display_id().cmp(b.display_id()))
                .then_with(|| a.folder_name.cmp(&b.folder_name)),
        }
    });
    ordered
}

fn merge_enabled_data_packs(
    assets_dir: &Path,
    discovered: &[DiscoveredMod],
    enabled_order: &[String],
) -> MergedModPacks {
    match try_merge_enabled_data_packs(assets_dir, discovered, enabled_order) {
        Ok(merged) => merged,
        Err(err) => {
            warn!("Failed to merge mod data packs ({err}); using vanilla fallbacks");
            MergedModPacks {
                active_stamps: Vec::new(),
                mod_set_hash: vanilla_mod_set_hash(),
                planet_dirs: Vec::new(),
                ruleset: RulesetConfig::vanilla(),
                theme: UiTheme::load_or_default(assets_dir),
            }
        }
    }
}

/// Merge enabled mod data packs (`planets/`, `economy.ron`, `ui/theme.ron`) in exact load order.
///
/// # Errors
///
/// Returns a descriptive error string if any enabled mod's `economy.ron` or `ui/theme.ron`
/// fails parsing or validation.
pub fn try_merge_enabled_data_packs(
    assets_dir: &Path,
    discovered: &[DiscoveredMod],
    enabled_order: &[String],
) -> Result<MergedModPacks, String> {
    let by_id: BTreeMap<&str, &DiscoveredMod> = discovered
        .iter()
        .filter(|m| m.is_valid())
        .filter_map(|m| m.id().map(|id| (id, m)))
        .collect();

    let mut active_stamps = Vec::with_capacity(enabled_order.len());
    let mut planet_dirs = Vec::new();
    let mut ruleset = RulesetConfig::vanilla();
    let mut theme = UiTheme::load_or_default(assets_dir);

    for id in enabled_order {
        let Some(entry) = by_id.get(id.as_str()).copied() else {
            return Err(format!("Enabled mod '{id}' is missing or invalid"));
        };
        let Some(stamp) = entry.to_stamp() else {
            return Err(format!("Enabled mod '{id}' has no valid manifest"));
        };
        active_stamps.push(stamp);

        let planets_dir = entry.dir.join("planets");
        if planets_dir.is_dir() {
            planet_dirs.push((id.clone(), planets_dir));
        }

        let economy_path = entry.dir.join("economy.ron");
        if economy_path.is_file() {
            let raw = fs::read_to_string(&economy_path)
                .map_err(|err| format!("Mod '{id}' failed to read economy.ron: {err}"))?;
            let patch = RulesetOverride::from_ron_str(&raw)
                .map_err(|err| format!("Mod '{id}' economy.ron error: {err}"))?;
            ruleset
                .apply_override(&patch)
                .map_err(|err| format!("Mod '{id}' economy.ron invalid: {err}"))?;
        }

        let theme_path = entry.dir.join("ui").join("theme.ron");
        if theme_path.is_file() {
            let raw = fs::read_to_string(&theme_path)
                .map_err(|err| format!("Mod '{id}' failed to read ui/theme.ron: {err}"))?;
            let patch = UiThemeOverride::from_ron_str(&raw)
                .map_err(|err| format!("Mod '{id}' ui/theme.ron error: {err}"))?;
            theme
                .apply_override(&patch)
                .map_err(|err| format!("Mod '{id}' ui/theme.ron invalid: {err}"))?;
        }
    }

    let mod_set_hash = compute_mod_set_hash(&active_stamps);

    Ok(MergedModPacks {
        active_stamps,
        mod_set_hash,
        planet_dirs,
        ruleset,
        theme,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    use sim_core::{BuildingKind, PlanetProfile};

    use crate::ui::RgbaColor;
    use crate::ui::main_menu::discover_planets_with_mod_dirs;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempModEnv {
        root: PathBuf,
        assets_dir: PathBuf,
        mods_dir: PathBuf,
        enabled_file: PathBuf,
    }

    impl TempModEnv {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "chokeprice_mods_{label}_{}_{seq}",
                std::process::id()
            ));
            let assets_dir = root.join("assets");
            let mods_dir = root.join("mods");
            let config_dir = root.join("config");
            fs::create_dir_all(assets_dir.join("planets")).expect("create assets/planets");
            fs::create_dir_all(&mods_dir).expect("create mods_dir");
            fs::create_dir_all(&config_dir).expect("create config_dir");
            Self {
                root,
                assets_dir,
                mods_dir,
                enabled_file: config_dir.join("mods_enabled.ron"),
            }
        }

        fn write_mod(&self, folder: &str, mod_ron: &str) -> PathBuf {
            let dir = self.mods_dir.join(folder);
            fs::create_dir_all(&dir).expect("create mod dir");
            fs::write(dir.join("mod.ron"), mod_ron).expect("write mod.ron");
            dir
        }
    }

    impl Drop for TempModEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn discovers_and_isolates_invalid_mod_ron() {
        let env = TempModEnv::new("invalid_iso");
        env.write_mod(
            "valid_pack",
            r#"(
                id: "valid_pack",
                name: "Valid Pack",
                version: "1.0.0",
                author: "Tester",
                description: "Clean mod.",
            )"#,
        );
        env.write_mod("broken_syntax", "((( not valid ron");
        env.write_mod(
            "broken_id",
            r#"(
                id: "Invalid Upper",
                name: "Bad ID",
                version: "1.0.0",
            )"#,
        );
        env.write_mod(
            "future_game",
            r#"(
                id: "future_game",
                name: "Future Mod",
                version: "1.0.0",
                min_game_version: Some("99.0.0"),
            )"#,
        );
        // Folder with no mod.ron at all
        fs::create_dir_all(env.mods_dir.join("empty_folder")).expect("create empty mod folder");

        let (mut registry, _theme) = ModRegistry::load_from_dirs(
            &env.assets_dir,
            &[("mods", env.mods_dir.clone())],
            Some(&env.enabled_file),
        );

        assert_eq!(registry.discovered().len(), 5);
        assert_eq!(registry.mod_set_hash(), vanilla_mod_set_hash());

        let valid = registry
            .discovered()
            .iter()
            .find(|m| m.folder_name == "valid_pack")
            .expect("valid_pack present");
        assert!(valid.is_valid());

        for bad_folder in ["broken_syntax", "broken_id", "future_game", "empty_folder"] {
            let entry = registry
                .discovered()
                .iter()
                .find(|m| m.folder_name == bad_folder)
                .expect("broken folder present");
            assert!(!entry.is_valid(), "{bad_folder} must be marked invalid");
            assert!(entry.status.error().is_some());
        }

        // Broken mods cannot be enabled.
        assert!(
            registry
                .apply_selection(
                    vec!["future_game".to_owned()],
                    &env.assets_dir,
                    Some(&env.enabled_file),
                )
                .is_err()
        );
        assert!(registry.enabled_order().is_empty());
    }

    #[test]
    fn validates_missing_and_circular_dependencies() {
        let env = TempModEnv::new("deps");
        env.write_mod(
            "core_lib",
            r#"(id: "core_lib", name: "Core Lib", version: "1.0.0")"#,
        );
        env.write_mod(
            "addon_ok",
            r#"(id: "addon_ok", name: "Addon OK", version: "1.0.0", dependencies: ["core_lib"])"#,
        );
        env.write_mod(
            "needs_missing",
            r#"(id: "needs_missing", name: "Needs Missing", version: "1.0.0", dependencies: ["ghost_mod"])"#,
        );
        env.write_mod(
            "cycle_a",
            r#"(id: "cycle_a", name: "Cycle A", version: "1.0.0", dependencies: ["cycle_b"])"#,
        );
        env.write_mod(
            "cycle_b",
            r#"(id: "cycle_b", name: "Cycle B", version: "1.0.0", dependencies: ["cycle_a"])"#,
        );

        let (mut registry, _) = ModRegistry::load_from_dirs(
            &env.assets_dir,
            &[("mods", env.mods_dir.clone())],
            Some(&env.enabled_file),
        );

        let find_status = |id: &str| {
            registry
                .discovered()
                .iter()
                .find(|m| m.id() == Some(id))
                .expect("mod exists")
                .status
                .clone()
        };

        assert_eq!(find_status("core_lib"), ModValidationStatus::Valid);
        assert_eq!(find_status("addon_ok"), ModValidationStatus::Valid);
        assert!(matches!(
            find_status("needs_missing"),
            ModValidationStatus::Invalid(msg) if msg.contains("ghost_mod")
        ));
        assert!(matches!(
            find_status("cycle_a"),
            ModValidationStatus::Invalid(msg) if msg.contains("circular")
        ));
        assert!(matches!(
            find_status("cycle_b"),
            ModValidationStatus::Invalid(msg) if msg.contains("circular")
        ));

        // Enabling addon_ok without core_lib must fail cleanly.
        assert!(
            registry
                .apply_selection(
                    vec!["addon_ok".to_owned()],
                    &env.assets_dir,
                    Some(&env.enabled_file),
                )
                .is_err()
        );
        // Enabling both succeeds.
        assert!(
            registry
                .apply_selection(
                    vec!["core_lib".to_owned(), "addon_ok".to_owned()],
                    &env.assets_dir,
                    Some(&env.enabled_file),
                )
                .is_ok()
        );
    }

    #[test]
    fn persists_and_reloads_enabled_order() {
        let env = TempModEnv::new("persist_order");
        env.write_mod("alpha", r#"(id: "alpha", name: "Alpha", version: "0.1.0")"#);
        env.write_mod("beta", r#"(id: "beta", name: "Beta", version: "0.2.0")"#);

        let (mut registry, _) = ModRegistry::load_from_dirs(
            &env.assets_dir,
            &[("mods", env.mods_dir.clone())],
            Some(&env.enabled_file),
        );
        registry
            .apply_selection(
                vec!["beta".to_owned(), "alpha".to_owned()],
                &env.assets_dir,
                Some(&env.enabled_file),
            )
            .expect("apply mod order");
        let saved_hash = registry.mod_set_hash();
        assert!(env.enabled_file.is_file());

        let (reloaded, _) = ModRegistry::load_from_dirs(
            &env.assets_dir,
            &[("mods", env.mods_dir.clone())],
            Some(&env.enabled_file),
        );
        assert_eq!(reloaded.enabled_order(), &["beta", "alpha"]);
        assert_eq!(reloaded.mod_set_hash(), saved_hash);

        // Corrupt mods_enabled.ron falls back cleanly to vanilla without panicking.
        fs::write(&env.enabled_file, "broken ron {{{").expect("write corrupt config");
        let (fallback, _) = ModRegistry::load_from_dirs(
            &env.assets_dir,
            &[("mods", env.mods_dir.clone())],
            Some(&env.enabled_file),
        );
        assert!(fallback.enabled_order().is_empty());
        assert_eq!(fallback.mod_set_hash(), vanilla_mod_set_hash());
        assert!(!fallback.last_warnings().is_empty());
    }

    #[test]
    fn mod_set_hash_stability_and_content_sensitivity() {
        let env = TempModEnv::new("hash_stability");
        let dir_a = env.write_mod("mod_a", r#"(id: "mod_a", name: "Mod A", version: "1.0.0")"#);
        fs::write(dir_a.join("economy.ron"), "(cost_conduit_milli: 3_000)").expect("write econ A");
        let dir_b = env.write_mod("mod_b", r#"(id: "mod_b", name: "Mod B", version: "1.0.0")"#);
        fs::write(dir_b.join("economy.ron"), "(alloy_price_milli: 22_000)").expect("write econ B");

        let (mut r1, _) =
            ModRegistry::load_from_dirs(&env.assets_dir, &[("mods", env.mods_dir.clone())], None);
        r1.apply_selection(
            vec!["mod_a".to_owned(), "mod_b".to_owned()],
            &env.assets_dir,
            None,
        )
        .expect("apply A, B");
        let h_ab = r1.mod_set_hash();

        let (mut r2, _) =
            ModRegistry::load_from_dirs(&env.assets_dir, &[("mods", env.mods_dir.clone())], None);
        r2.apply_selection(
            vec!["mod_b".to_owned(), "mod_a".to_owned()],
            &env.assets_dir,
            None,
        )
        .expect("apply B, A");
        let h_ba = r2.mod_set_hash();

        assert_eq!(h_ab, h_ba, "mod_set_hash is canonical across load orders");
        assert_ne!(h_ab, vanilla_mod_set_hash());

        // Mutating an economy data-pack file changes content_hash and mod_set_hash.
        fs::write(dir_a.join("economy.ron"), "(cost_conduit_milli: 4_000)").expect("update econ A");
        r1.rescan(&env.assets_dir, &[("mods", env.mods_dir.clone())]);
        assert_ne!(r1.mod_set_hash(), h_ab);
    }

    #[test]
    fn load_order_planet_economy_and_theme_override_precedence() {
        let env = TempModEnv::new("precedence");
        fs::write(
            env.assets_dir.join("planets/mars_prototype.ron"),
            r#"(
                id: "mars_prototype",
                name: "Mars Core",
                seed: 100,
                width: 32,
                height: 32,
                iron_density_milli: 1000,
                silicon_density_milli: 800,
                solar_efficiency_milli: 900,
                starting_credits_milli: 2000000,
            )"#,
        )
        .expect("write core mars");

        let dir_1 = env.write_mod(
            "pack_one",
            r#"(id: "pack_one", name: "Pack One", version: "1.0.0")"#,
        );
        fs::create_dir_all(dir_1.join("planets")).expect("planets 1");
        fs::create_dir_all(dir_1.join("ui")).expect("ui 1");
        fs::write(
            dir_1.join("planets/mars_prototype.ron"),
            r#"(
                id: "mars_prototype",
                name: "Mars Overridden One",
                seed: 200,
                width: 48,
                height: 48,
                iron_density_milli: 1200,
                silicon_density_milli: 900,
                solar_efficiency_milli: 950,
                starting_credits_milli: 2500000,
            )"#,
        )
        .expect("write planet 1");
        fs::write(
            dir_1.join("economy.ron"),
            "(cost_conduit_milli: 2_000, alloy_price_milli: 20_000)",
        )
        .expect("write econ 1");
        fs::write(
            dir_1.join("ui/theme.ron"),
            "(panel_border: (0.10, 0.70, 0.90, 1.0), corner_radius_px: 12.0)",
        )
        .expect("write theme 1");

        let dir_2 = env.write_mod(
            "pack_two",
            r#"(id: "pack_two", name: "Pack Two", version: "1.0.0")"#,
        );
        fs::create_dir_all(dir_2.join("planets")).expect("planets 2");
        fs::create_dir_all(dir_2.join("ui")).expect("ui 2");
        fs::write(
            dir_2.join("planets/mars_prototype.ron"),
            r#"(
                id: "mars_prototype",
                name: "Mars Overridden Two",
                seed: 300,
                width: 64,
                height: 64,
                iron_density_milli: 1500,
                silicon_density_milli: 1100,
                solar_efficiency_milli: 1000,
                starting_credits_milli: 3000000,
            )"#,
        )
        .expect("write planet 2 override");
        fs::write(
            dir_2.join("planets/titan_basin.ron"),
            r#"(
                id: "titan_basin",
                name: "Titan Basin",
                seed: 400,
                width: 32,
                height: 32,
                iron_density_milli: 800,
                silicon_density_milli: 1400,
                solar_efficiency_milli: 350,
                starting_credits_milli: 4000000,
            )"#,
        )
        .expect("write titan planet");
        fs::write(dir_2.join("economy.ron"), "(alloy_price_milli: 35_000)").expect("write econ 2");
        fs::write(dir_2.join("ui/theme.ron"), "(corner_radius_px: 3.0)").expect("write theme 2");

        let (mut registry, _) = ModRegistry::load_from_dirs(
            &env.assets_dir,
            &[("mods", env.mods_dir.clone())],
            Some(&env.enabled_file),
        );
        let merged_theme = registry
            .apply_selection(
                vec!["pack_one".to_owned(), "pack_two".to_owned()],
                &env.assets_dir,
                Some(&env.enabled_file),
            )
            .expect("apply pack_one then pack_two");

        // Economy: pack_two wins alloy_price_milli, pack_one's cost_conduit_milli is preserved.
        let rules = registry.merged_ruleset();
        assert_eq!(rules.build_cost_milli(BuildingKind::Conduit), 2_000);
        assert_eq!(rules.alloy_price_milli, 35_000);

        // Theme: pack_two wins corner_radius_px, pack_one's panel_border is preserved.
        assert_eq!(merged_theme.panel_border, RgbaColor(0.10, 0.70, 0.90, 1.0));
        assert!((merged_theme.corner_radius_px - 3.0).abs() < f32::EPSILON);

        // Planets: mars_prototype overridden by pack_two, titan_basin appended.
        let fallback = PlanetProfile {
            id: "fallback".to_owned(),
            name: "Fallback".to_owned(),
            seed: 1,
            width: 16,
            height: 16,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        };
        let planet_dirs = registry.planet_dirs();
        let planets = discover_planets_with_mod_dirs(&env.assets_dir, &planet_dirs, &fallback);
        assert_eq!(planets.len(), 2);
        assert_eq!(planets[0].profile.id, "mars_prototype");
        assert_eq!(planets[0].profile.name, "Mars Overridden Two");
        assert_eq!(planets[0].source_label, "pack_two");
        assert_eq!(planets[1].profile.id, "titan_basin");
        assert_eq!(planets[1].source_label, "pack_two");
    }
}
