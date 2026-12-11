// SPDX-License-Identifier: MPL-2.0
//! Atomic `.cpsave` disk I/O, slot-name sanitization, header-only save catalog, and solo autosave.

use core::fmt;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bevy::prelude::*;
use sim_core::{
    MAX_SAVE_HEADER_BYTES, ModStamp, SAVE_ENVELOPE_PREFIX_LEN, SaveError, SaveHeader, SimWorld,
    compute_mod_set_hash, decode_save, encode_save, peek_header,
};

use crate::mods::ModRegistry;
use crate::paths::UserDirs;
use crate::settings::UserSettings;
use crate::sim::{HudToast, LocalSimWorld, is_solo_mode};
use crate::state::{AppState, PlayState};
use crate::ui::SavesRootDir;

/// File extension for Chokeprice binary save files.
pub const SAVE_EXTENSION: &str = "cpsave";
/// Canonical file stem used for automatic solo checkpoints.
pub const AUTOSAVE_SLOT_STEM: &str = "autosave";
/// Maximum character length allowed for user-provided slot names.
pub const MAX_SLOT_NAME_CHARS: usize = 48;

const WINDOWS_RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validated, traversal-safe save slot stem (maps to `<stem>.cpsave`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlotName(String);

impl SlotName {
    /// Validate and normalize a user-supplied slot name into a safe file stem.
    ///
    /// Rejects empty strings, path separators, colons, NUL bytes, leading dots,
    /// non-ASCII/punctuation characters outside `[A-Za-z0-9 _-]`, excessive length,
    /// and Windows reserved device names. Spaces normalize to `_`.
    ///
    /// # Errors
    ///
    /// Returns [`SaveIoError::InvalidSlotName`] if validation fails.
    pub fn new(raw: &str) -> Result<Self, SaveIoError> {
        if raw.contains('\0') || raw.contains('/') || raw.contains('\\') || raw.contains(':') {
            return Err(SaveIoError::InvalidSlotName(
                "slot name cannot contain path separators, colons, or NUL bytes",
            ));
        }

        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(SaveIoError::InvalidSlotName("slot name cannot be empty"));
        }
        if trimmed == "." || trimmed == ".." || trimmed.starts_with('.') {
            return Err(SaveIoError::InvalidSlotName(
                "slot name cannot start with '.'",
            ));
        }
        if trimmed.chars().count() > MAX_SLOT_NAME_CHARS {
            return Err(SaveIoError::InvalidSlotName(
                "slot name exceeds 48 characters",
            ));
        }
        if !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '_' | '-'))
        {
            return Err(SaveIoError::InvalidSlotName(
                "slot name may only use letters, digits, spaces, '_' or '-'",
            ));
        }

        let stem: String = trimmed
            .chars()
            .map(|ch| if ch == ' ' { '_' } else { ch })
            .collect();
        if stem.chars().all(|ch| ch == '_') {
            return Err(SaveIoError::InvalidSlotName("slot name cannot be empty"));
        }

        let upper = stem.to_ascii_uppercase();
        if WINDOWS_RESERVED_STEMS.contains(&upper.as_str()) {
            return Err(SaveIoError::InvalidSlotName(
                "slot name uses a reserved system device name",
            ));
        }

        Ok(Self(stem))
    }

    /// Borrow the normalized file stem without extension.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Return `<stem>.cpsave`.
    #[must_use]
    pub fn filename(&self) -> String {
        format!("{}.{SAVE_EXTENSION}", self.0)
    }
}

impl fmt::Display for SlotName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Non-blocking warning returned when a loaded `.cpsave` header's `active_mods` differ from
/// currently enabled mods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveModMismatchWarning {
    pub expected_hash: [u8; 32],
    pub found_hash: [u8; 32],
    pub message: String,
}

/// Errors produced by client save/load disk operations.
#[derive(Debug)]
pub enum SaveIoError {
    InvalidSlotName(&'static str),
    InvalidDestinationPath,
    NotFound(PathBuf),
    Io {
        op: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    Encode(SaveError),
    Decode(SaveError),
}

impl fmt::Display for SaveIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSlotName(reason) => f.write_str(reason),
            Self::InvalidDestinationPath => {
                f.write_str("resolved destination path escaped target directory")
            }
            Self::NotFound(path) => write!(f, "save file not found: {}", path.display()),
            Self::Io { op, path, source } => {
                write!(f, "failed to {op} {}: {source}", path.display())
            }
            Self::Encode(err) => write!(f, "failed to encode save: {err}"),
            Self::Decode(err) => write!(f, "corrupt or incompatible save: {err}"),
        }
    }
}

impl std::error::Error for SaveIoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Encode(err) | Self::Decode(err) => Some(err),
            _ => None,
        }
    }
}

/// Metadata entry for a valid `.cpsave` file discovered in `saves_dir`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveSlotEntry {
    pub slot: SlotName,
    pub path: PathBuf,
    pub header: SaveHeader,
    pub mod_compatible: bool,
}

/// Resource indexing discovered save slots sorted newest-first alongside skipped corrupt files.
#[derive(Resource, Default, Clone, Debug, PartialEq, Eq)]
pub struct SaveCatalog {
    pub entries: Vec<SaveSlotEntry>,
    pub invalid: Vec<(PathBuf, String)>,
}

impl SaveCatalog {
    /// Return the newest valid `.cpsave` entry, if any exist.
    #[must_use]
    pub fn newest(&self) -> Option<&SaveSlotEntry> {
        self.entries.first()
    }

    /// Return `true` when at least one valid save exists.
    #[must_use]
    pub const fn has_saves(&self) -> bool {
        !self.entries.is_empty()
    }

    /// Return `true` if a slot with `slot` already exists in the catalog.
    #[must_use]
    pub fn contains_slot(&self, slot: &SlotName) -> bool {
        self.entries.iter().any(|entry| &entry.slot == slot)
    }
}

/// Message emitted when a save slot replaces the live solo [`LocalSimWorld`] in-place.
#[derive(Message, Clone, Copy, Debug, Default)]
pub struct WorldReloaded;

/// Repeating timer driving periodic solo autosaves into `autosave.cpsave`.
#[derive(Resource, Debug)]
pub struct AutosaveTimer {
    pub timer: Timer,
    pub interval_mins: u32,
}

impl Default for AutosaveTimer {
    fn default() -> Self {
        let interval_mins = 5;
        Self {
            timer: Timer::new(
                Duration::from_secs(u64::from(interval_mins) * 60),
                TimerMode::Repeating,
            ),
            interval_mins,
        }
    }
}

impl AutosaveTimer {
    /// Update the timer interval in minutes (`0` disables autosaving) and reset progress.
    pub fn configure(&mut self, interval_mins: u32) {
        self.interval_mins = interval_mins;
        self.timer.reset();
        if interval_mins == 0 {
            self.timer.pause();
        } else {
            self.timer
                .set_duration(Duration::from_secs(u64::from(interval_mins) * 60));
            self.timer.unpause();
        }
    }
}

/// Plugin registering [`SaveCatalog`], [`AutosaveTimer`], [`WorldReloaded`], and solo autosave.
pub struct PersistencePlugin;

impl Plugin for PersistencePlugin {
    fn build(&self, app: &mut App) {
        if app.world().get_resource::<SaveCatalog>().is_none() {
            app.init_resource::<SaveCatalog>();
        }
        if app.world().get_resource::<AutosaveTimer>().is_none() {
            let interval_mins = app
                .world()
                .get_resource::<UserSettings>()
                .map_or(5, |s| s.gameplay.autosave_interval_mins);
            let mut timer = AutosaveTimer::default();
            timer.configure(interval_mins);
            app.insert_resource(timer);
        }

        app.add_message::<WorldReloaded>()
            .add_systems(OnEnter(AppState::InGame), reset_autosave_timer)
            .add_systems(
                Update,
                (
                    sync_autosave_interval.run_if(resource_changed::<UserSettings>),
                    reset_autosave_timer.run_if(on_message::<WorldReloaded>),
                    run_autosave.run_if(
                        in_state(AppState::InGame)
                            .and_then(in_state(PlayState::Running))
                            .and_then(is_solo_mode),
                    ),
                )
                    .chain(),
            );
    }
}

/// Sample the OS wall-clock timestamp in Unix seconds (never invoked inside `sim_core`).
#[must_use]
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Resolve the active saves directory from [`SavesRootDir`] or [`UserDirs`].
#[must_use]
pub fn resolve_active_saves_dir(
    saves_root: Option<&SavesRootDir>,
    user_dirs: Option<&UserDirs>,
) -> Option<PathBuf> {
    if let Some(root) = saves_root {
        return Some(root.0.clone());
    }
    user_dirs.map(|dirs| dirs.saves_dir.clone())
}

/// Resolve and double-check a slot path inside `saves_dir`.
///
/// # Errors
///
/// Returns [`SaveIoError::InvalidDestinationPath`] if path components escape `saves_dir`.
pub fn slot_path(saves_dir: &Path, slot: &SlotName) -> Result<PathBuf, SaveIoError> {
    let filename = slot.filename();
    let rel = Path::new(&filename);
    let mut components = rel.components();
    if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
        return Err(SaveIoError::InvalidDestinationPath);
    }

    let full = saves_dir.join(rel);
    if full.parent() != Some(saves_dir) {
        return Err(SaveIoError::InvalidDestinationPath);
    }
    if full.extension().and_then(|ext| ext.to_str()) != Some(SAVE_EXTENSION) {
        return Err(SaveIoError::InvalidDestinationPath);
    }
    Ok(full)
}

/// Atomically write `bytes` to `final_path` via `<filename>.tmp` -> flush + sync -> rename.
///
/// Creates parent directories lazily only on write. Preserves any pre-existing file at
/// `final_path` if writing or syncing the temporary file fails.
///
/// # Errors
///
/// Returns [`SaveIoError`] on path, directory creation, write, sync, or rename failure.
pub(crate) fn write_file_atomic(final_path: &Path, bytes: &[u8]) -> Result<(), SaveIoError> {
    let parent = final_path
        .parent()
        .ok_or(SaveIoError::InvalidDestinationPath)?;
    let file_name = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(SaveIoError::InvalidDestinationPath)?;

    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent).map_err(|source| SaveIoError::Io {
            op: "create directory",
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let tmp_path = parent.join(format!("{file_name}.tmp"));

    let write_result = (|| -> Result<(), SaveIoError> {
        let mut file = File::create(&tmp_path).map_err(|source| SaveIoError::Io {
            op: "create temp file",
            path: tmp_path.clone(),
            source,
        })?;
        file.write_all(bytes).map_err(|source| SaveIoError::Io {
            op: "write temp file",
            path: tmp_path.clone(),
            source,
        })?;
        file.flush().map_err(|source| SaveIoError::Io {
            op: "flush temp file",
            path: tmp_path.clone(),
            source,
        })?;
        file.sync_all().map_err(|source| SaveIoError::Io {
            op: "sync temp file",
            path: tmp_path.clone(),
            source,
        })?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(source) = fs::rename(&tmp_path, final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(SaveIoError::Io {
            op: "rename save file",
            path: final_path.to_path_buf(),
            source,
        });
    }

    #[cfg(unix)]
    if !parent.as_os_str().is_empty()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }

    Ok(())
}

/// Read only the `12 + header_len` byte prefix of a `.cpsave` file and decode its [`SaveHeader`].
///
/// Never allocates or reads the `SimWorld` payload tail.
///
/// # Errors
///
/// Returns [`SaveIoError`] if the file is missing, unreadable, truncated, or has an invalid header.
pub fn read_header_prefix(path: &Path) -> Result<SaveHeader, SaveIoError> {
    let mut file = File::open(path).map_err(|source| {
        if source.kind() == ErrorKind::NotFound {
            SaveIoError::NotFound(path.to_path_buf())
        } else {
            SaveIoError::Io {
                op: "open save header",
                path: path.to_path_buf(),
                source,
            }
        }
    })?;

    let mut prefix = Vec::with_capacity(SAVE_ENVELOPE_PREFIX_LEN);
    Read::by_ref(&mut file)
        .take(SAVE_ENVELOPE_PREFIX_LEN as u64)
        .read_to_end(&mut prefix)
        .map_err(|source| SaveIoError::Io {
            op: "read save prefix",
            path: path.to_path_buf(),
            source,
        })?;

    if prefix.len() < SAVE_ENVELOPE_PREFIX_LEN {
        return peek_header(&prefix).map_err(SaveIoError::Decode);
    }

    let len_bytes: [u8; 4] = prefix[8..12]
        .try_into()
        .map_err(|_| SaveIoError::Decode(SaveError::TruncatedEnvelope { actual_len: 12 }))?;
    let header_len = u32::from_le_bytes(len_bytes);

    if (header_len as usize) > MAX_SAVE_HEADER_BYTES {
        // Let `peek_header` validate magic/version first and report `HeaderTooLarge` without allocating.
        return peek_header(&prefix).map_err(SaveIoError::Decode);
    }

    let mut envelope = Vec::with_capacity(SAVE_ENVELOPE_PREFIX_LEN + header_len as usize);
    envelope.extend_from_slice(&prefix);
    file.take(u64::from(header_len))
        .read_to_end(&mut envelope)
        .map_err(|source| SaveIoError::Io {
            op: "read save header",
            path: path.to_path_buf(),
            source,
        })?;

    peek_header(&envelope).map_err(SaveIoError::Decode)
}

/// Scan `saves_dir` using fast header-only peeks, returning entries sorted newest-first.
#[must_use]
pub fn scan_saves_dir(saves_dir: &Path, local_mods: &[ModStamp]) -> SaveCatalog {
    let mut catalog = SaveCatalog::default();
    let local_mod_hash = compute_mod_set_hash(local_mods);

    let entries = match fs::read_dir(saves_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == ErrorKind::NotFound => return catalog,
        Err(err) => {
            warn!(
                "Failed to read saves directory {}: {err}",
                saves_dir.display()
            );
            return catalog;
        }
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some(SAVE_EXTENSION) {
            continue;
        }

        let Some(raw_stem) = path.file_stem().and_then(|s| s.to_str()) else {
            catalog
                .invalid
                .push((path, "non-UTF-8 save filename".to_owned()));
            continue;
        };
        let slot = match SlotName::new(raw_stem) {
            Ok(slot) => slot,
            Err(err) => {
                catalog.invalid.push((path, err.to_string()));
                continue;
            }
        };

        match read_header_prefix(&path) {
            Ok(header) => {
                let mod_compatible = compute_mod_set_hash(&header.active_mods) == local_mod_hash;
                catalog.entries.push(SaveSlotEntry {
                    slot,
                    path,
                    header,
                    mod_compatible,
                });
            }
            Err(err) => {
                catalog.invalid.push((path, err.to_string()));
            }
        }
    }

    catalog.entries.sort_by(|a, b| {
        b.header
            .saved_unix_secs
            .cmp(&a.header.saved_unix_secs)
            .then_with(|| a.slot.cmp(&b.slot))
            .then_with(|| a.path.cmp(&b.path))
    });
    catalog.invalid.sort_by(|a, b| a.0.cmp(&b.0));
    catalog
}

/// Encode `world` and atomically write it to `<saves_dir>/<slot>.cpsave`.
///
/// # Errors
///
/// Returns [`SaveIoError`] if encoding or atomic disk I/O fails.
pub fn save_world_to_slot(
    saves_dir: &Path,
    slot: &SlotName,
    display_name: &str,
    world: &SimWorld,
    saved_unix_secs: u64,
    active_mods: &[ModStamp],
) -> Result<SaveSlotEntry, SaveIoError> {
    let path = slot_path(saves_dir, slot)?;
    let bytes = encode_save(world, display_name, saved_unix_secs, active_mods)
        .map_err(SaveIoError::Encode)?;
    write_file_atomic(&path, &bytes)?;
    let header = peek_header(&bytes).map_err(SaveIoError::Decode)?;
    Ok(SaveSlotEntry {
        slot: slot.clone(),
        path,
        header,
        mod_compatible: true,
    })
}

/// Read, `blake3`-verify, and decode an arbitrary `.cpsave` file path, returning a non-blocking
/// [`SaveModMismatchWarning`] when `header.active_mods` differs from `local_mods`.
///
/// # Errors
///
/// Returns [`SaveIoError`] if the file is missing, unreadable, or corrupt.
pub fn load_save_from_path(
    path: &Path,
    local_mods: &[ModStamp],
) -> Result<(SaveHeader, SimWorld, Option<SaveModMismatchWarning>), SaveIoError> {
    let bytes = fs::read(path).map_err(|source| {
        if source.kind() == ErrorKind::NotFound {
            SaveIoError::NotFound(path.to_path_buf())
        } else {
            SaveIoError::Io {
                op: "read save file",
                path: path.to_path_buf(),
                source,
            }
        }
    })?;

    let (header, world) = decode_save(&bytes).map_err(SaveIoError::Decode)?;
    let expected_hash = compute_mod_set_hash(local_mods);
    let found_hash = compute_mod_set_hash(&header.active_mods);
    let mod_warning = if expected_hash != found_hash {
        Some(SaveModMismatchWarning {
            expected_hash,
            found_hash,
            message: format!(
                "Mod mismatch warning: save uses {:02x}{:02x}.. while active mods are {:02x}{:02x}..; economy or gameplay behavior may differ.",
                found_hash[0], found_hash[1], expected_hash[0], expected_hash[1]
            ),
        })
    } else {
        None
    };

    Ok((header, world, mod_warning))
}

/// Read, `blake3`-verify, and decode `<saves_dir>/<slot>.cpsave`, returning a non-blocking
/// [`SaveModMismatchWarning`] if `header.active_mods` differs from `local_mods`.
///
/// # Errors
///
/// Returns [`SaveIoError`] if the file is missing, unreadable, or corrupt.
pub fn load_slot(
    saves_dir: &Path,
    slot: &SlotName,
    local_mods: &[ModStamp],
) -> Result<(SaveHeader, SimWorld, Option<SaveModMismatchWarning>), SaveIoError> {
    let path = slot_path(saves_dir, slot)?;
    load_save_from_path(&path, local_mods)
}

/// Delete `<saves_dir>/<slot>.cpsave`.
///
/// # Errors
///
/// Returns [`SaveIoError::NotFound`] or [`SaveIoError::Io`] on removal failure.
pub fn delete_slot(saves_dir: &Path, slot: &SlotName) -> Result<(), SaveIoError> {
    let path = slot_path(saves_dir, slot)?;
    fs::remove_file(&path).map_err(|source| {
        if source.kind() == ErrorKind::NotFound {
            SaveIoError::NotFound(path)
        } else {
            SaveIoError::Io {
                op: "delete save file",
                path,
                source,
            }
        }
    })
}

/// Format a Unix timestamp as `YYYY-MM-DD HH:MM UTC` without external date crates.
#[must_use]
pub fn format_utc_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;

    // Howard Hinnant's civil-from-days algorithm in pure integer arithmetic.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

fn sync_autosave_interval(settings: Res<UserSettings>, mut timer: ResMut<AutosaveTimer>) {
    timer.configure(settings.gameplay.autosave_interval_mins);
}

fn reset_autosave_timer(mut timer: ResMut<AutosaveTimer>) {
    timer.timer.reset();
}

#[allow(clippy::too_many_arguments)]
fn run_autosave(
    time: Res<Time>,
    settings: Res<UserSettings>,
    mut timer: ResMut<AutosaveTimer>,
    sim: Res<LocalSimWorld>,
    saves_root: Option<Res<SavesRootDir>>,
    user_dirs: Option<Res<UserDirs>>,
    mods: Option<Res<ModRegistry>>,
    mut catalog: ResMut<SaveCatalog>,
    mut toast: ResMut<HudToast>,
) {
    if settings.gameplay.autosave_interval_mins == 0 {
        return;
    }

    timer.timer.tick(time.delta());
    if !timer.timer.just_finished() {
        return;
    }

    let Some(saves_dir) = resolve_active_saves_dir(saves_root.as_deref(), user_dirs.as_deref())
    else {
        return;
    };
    let Ok(slot) = SlotName::new(AUTOSAVE_SLOT_STEM) else {
        return;
    };
    let active_mods = mods.as_deref().map_or(&[][..], ModRegistry::active_stamps);

    match save_world_to_slot(
        &saves_dir,
        &slot,
        "Autosave",
        sim.world(),
        now_unix_secs(),
        active_mods,
    ) {
        Ok(entry) => {
            *catalog = scan_saves_dir(&saves_dir, active_mods);
            toast.info(format!(
                "Autosaved {} (Tick {})",
                entry.header.save_name, entry.header.tick.0
            ));
        }
        Err(err) => {
            warn!("Autosave failed: {err}");
            toast.error(format!("Autosave failed: {err}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    use sim_core::PlanetProfile;

    use crate::sim::ToastKind;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "chokeprice_save_io_{label}_{}_{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample_world(seed: u64, ticks: u64) -> SimWorld {
        let profile = PlanetProfile {
            id: "mars_test".to_owned(),
            name: "Mars Test".to_owned(),
            seed,
            width: 16,
            height: 16,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        };
        let mut world = SimWorld::new(profile);
        for _ in 0..ticks {
            world.step();
        }
        world
    }

    #[test]
    fn slot_name_rejects_traversal_separators_reserved_and_empty() {
        for bad in [
            "",
            "   ",
            ".",
            "..",
            "../evil",
            "sub/slot",
            r"sub\slot",
            "C:evil",
            ".hidden",
            "bad.dot",
            "bad\0null",
            "CON",
            "com1",
            "LpT9",
            "NUL",
            "PRN",
            "AUX",
            "___",
            &"a".repeat(MAX_SLOT_NAME_CHARS + 1),
        ] {
            assert!(
                SlotName::new(bad).is_err(),
                "expected SlotName::new({bad:?}) to be rejected"
            );
        }

        let valid = SlotName::new("  My Colony-01 ").expect("valid slot");
        assert_eq!(valid.as_str(), "My_Colony-01");
        assert_eq!(valid.filename(), "My_Colony-01.cpsave");
    }

    #[test]
    fn catalog_sorts_newest_first_and_skips_corrupt_tmp_and_foreign_files() {
        let temp = TempDirGuard::new("catalog");
        let w1 = sample_world(1, 2);
        let w2 = sample_world(2, 5);

        let s_old = SlotName::new("old_colony").expect("slot");
        let s_new = SlotName::new("new_colony").expect("slot");
        save_world_to_slot(temp.path(), &s_old, "Old Colony", &w1, 1_700_000_000, &[])
            .expect("save old");
        save_world_to_slot(temp.path(), &s_new, "New Colony", &w2, 1_700_000_900, &[])
            .expect("save new");

        fs::write(temp.path().join("broken.cpsave"), b"NOT_A_SAVE").expect("write corrupt");
        fs::write(temp.path().join("in_progress.cpsave.tmp"), b"TEMP").expect("write tmp");
        fs::write(temp.path().join("notes.txt"), b"hello").expect("write txt");

        let catalog = scan_saves_dir(temp.path(), &[]);
        assert_eq!(catalog.entries.len(), 2);
        assert_eq!(catalog.entries[0].slot, s_new);
        assert_eq!(catalog.entries[1].slot, s_old);
        assert_eq!(catalog.newest().expect("newest").slot, s_new);
        assert_eq!(catalog.invalid.len(), 1);
        assert!(catalog.invalid[0].0.ends_with("broken.cpsave"));
    }

    #[test]
    fn header_scan_succeeds_when_payload_is_corrupt() {
        let temp = TempDirGuard::new("header_only");
        let world = sample_world(7, 4);
        let slot = SlotName::new("corrupt_tail").expect("slot");
        let entry = save_world_to_slot(
            temp.path(),
            &slot,
            "Corrupt Tail",
            &world,
            1_700_001_000,
            &[],
        )
        .expect("save");

        let mut bytes = fs::read(&entry.path).expect("read saved bytes");
        // Flip the final byte in the SimWorld payload (outside the header prefix).
        let last = bytes.last_mut().expect("non-empty save");
        *last ^= 0xFF;
        fs::write(&entry.path, &bytes).expect("overwrite with corrupt payload");

        let peeked = read_header_prefix(&entry.path).expect("header-only scan ignores tail");
        assert_eq!(peeked.save_name, "Corrupt Tail");
        assert_eq!(peeked.tick.0, 4);

        let err = load_slot(temp.path(), &slot, &[]).expect_err("full decode detects payload flip");
        assert!(matches!(err, SaveIoError::Decode(_)));
    }

    #[test]
    fn atomic_write_replaces_existing_and_leaves_no_tmp() {
        let temp = TempDirGuard::new("atomic");
        let slot = SlotName::new("slot_a").expect("slot");
        let w1 = sample_world(10, 1);
        let w2 = sample_world(10, 8);

        let e1 =
            save_world_to_slot(temp.path(), &slot, "First", &w1, 100, &[]).expect("first save");
        let e2 =
            save_world_to_slot(temp.path(), &slot, "Second", &w2, 200, &[]).expect("overwrite");

        assert_eq!(e1.path, e2.path);
        assert!(!temp.path().join("slot_a.cpsave.tmp").exists());
        let (hdr, loaded, warning) = load_slot(temp.path(), &slot, &[]).expect("load overwritten");
        assert!(warning.is_none());
        assert_eq!(hdr.save_name, "Second");
        assert_eq!(loaded.state_hash(), w2.state_hash());
    }

    #[test]
    fn failed_atomic_write_preserves_previous_slot() {
        let temp = TempDirGuard::new("atomic_fail");
        let target = temp.path().join("keep.cpsave");
        write_file_atomic(&target, b"ORIGINAL").expect("write original");

        // Block temp-file creation by creating a directory at `<target>.tmp`.
        let tmp_blocker = temp.path().join("keep.cpsave.tmp");
        fs::create_dir_all(&tmp_blocker).expect("create blocking dir");

        let err = write_file_atomic(&target, b"NEW_DATA").expect_err("write should fail");
        assert!(matches!(err, SaveIoError::Io { .. }));
        assert_eq!(fs::read(&target).expect("original intact"), b"ORIGINAL");
    }

    #[test]
    fn delete_slot_removes_file_and_rejects_unsafe_names() {
        let temp = TempDirGuard::new("delete");
        let slot = SlotName::new("removable").expect("slot");
        let world = sample_world(3, 1);
        let entry =
            save_world_to_slot(temp.path(), &slot, "Removable", &world, 50, &[]).expect("save");
        assert!(entry.path.is_file());

        delete_slot(temp.path(), &slot).expect("delete succeeds");
        assert!(!entry.path.exists());
        assert!(matches!(
            delete_slot(temp.path(), &slot),
            Err(SaveIoError::NotFound(_))
        ));
        assert!(SlotName::new("../outside").is_err());
    }

    #[test]
    fn disk_round_trip_preserves_state_hash_and_reports_corrupt_or_missing() {
        let temp = TempDirGuard::new("round_trip");
        let world = sample_world(99, 12);
        let slot = SlotName::new("ares_base").expect("slot");
        save_world_to_slot(temp.path(), &slot, "Ares Base", &world, 1_700_000_123, &[])
            .expect("save");

        let (hdr, loaded, warning) = load_slot(temp.path(), &slot, &[]).expect("load");
        assert_eq!(hdr.save_name, "Ares Base");
        assert_eq!(loaded.state_hash(), world.state_hash());
        assert!(warning.is_none());

        let missing = SlotName::new("missing").expect("slot");
        assert!(matches!(
            load_slot(temp.path(), &missing, &[]),
            Err(SaveIoError::NotFound(_))
        ));

        fs::write(temp.path().join("bad.cpsave"), b"CPSV\x01\x00\x00\x00").expect("write trunc");
        let bad_slot = SlotName::new("bad").expect("slot");
        assert!(matches!(
            load_slot(temp.path(), &bad_slot, &[]),
            Err(SaveIoError::Decode(_))
        ));
    }

    #[test]
    fn mod_mismatch_slot_flags_warning_without_blocking_load() {
        let temp = TempDirGuard::new("mods");
        let world = sample_world(5, 3);
        let slot = SlotName::new("modded").expect("slot");
        let mods = [ModStamp {
            id: "high_solar".to_owned(),
            version: "1.0.0".to_owned(),
            content_hash: [0xAB; 32],
        }];
        save_world_to_slot(temp.path(), &slot, "Modded", &world, 500, &mods).expect("save");

        let catalog = scan_saves_dir(temp.path(), &[]);
        assert_eq!(catalog.entries.len(), 1);
        assert!(!catalog.entries[0].mod_compatible);

        let (_hdr_mismatch, loaded_mismatch, warning) =
            load_slot(temp.path(), &slot, &[]).expect("mismatched save still loads with warning");
        assert_eq!(loaded_mismatch.state_hash(), world.state_hash());
        assert!(
            warning
                .as_ref()
                .is_some_and(|w| w.message.contains("Mod mismatch warning"))
        );

        let (_hdr_match, loaded_match, no_warning) =
            load_slot(temp.path(), &slot, &mods).expect("matching mods load cleanly");
        assert_eq!(loaded_match.state_hash(), world.state_hash());
        assert!(no_warning.is_none());
    }

    #[test]
    fn utc_timestamp_formats_known_epochs() {
        assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc_timestamp(1_700_000_000), "2023-11-14 22:13 UTC");
    }

    #[test]
    fn autosave_writes_only_in_solo_running_ingame_and_respects_zero_interval() {
        use bevy::state::app::StatesPlugin;
        use bevy::time::TimeUpdateStrategy;

        let temp = TempDirGuard::new("autosave");
        let world = sample_world(42, 2);

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            crate::state::StatePlugin {
                initial_state: AppState::InGame,
            },
        ))
        .insert_resource(SavesRootDir(temp.path().to_path_buf()))
        .insert_resource(LocalSimWorld::new(world))
        .insert_resource(UserSettings {
            gameplay: crate::settings::GameplaySettings {
                autosave_interval_mins: 1,
            },
            ..UserSettings::default()
        })
        .init_resource::<HudToast>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs(65)))
        .add_plugins(PersistencePlugin);

        app.finish();
        app.cleanup();
        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .set_max_delta(Duration::from_secs(120));
        app.update(); // zero-delta clock init

        // Paused: must not autosave even past 60s.
        app.world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        app.update();
        app.update();
        assert!(!temp.path().join("autosave.cpsave").exists());

        // Host mode while Running: must not autosave.
        app.world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Running);
        app.world_mut()
            .insert_resource(crate::net::NetSessionState::from_mode(
                crate::net::SessionMode::Host {
                    bind_addr: "127.0.0.1:0".parse().expect("addr"),
                    name: "Host".to_owned(),
                },
            ));
        app.update();
        app.update();
        assert!(!temp.path().join("autosave.cpsave").exists());

        // Interval = 0 in Solo Running: disabled.
        app.world_mut()
            .insert_resource(crate::net::NetSessionState::from_mode(
                crate::net::SessionMode::Solo,
            ));
        app.world_mut()
            .resource_mut::<UserSettings>()
            .gameplay
            .autosave_interval_mins = 0;
        app.update();
        app.update();
        assert!(!temp.path().join("autosave.cpsave").exists());

        // Interval = 1 min in Solo Running: writes autosave.cpsave.
        app.world_mut()
            .resource_mut::<UserSettings>()
            .gameplay
            .autosave_interval_mins = 1;
        app.update(); // reconfigures timer
        app.update(); // ticks 65s and triggers autosave
        assert!(temp.path().join("autosave.cpsave").is_file());
        assert_eq!(app.world().resource::<HudToast>().kind, ToastKind::Info);
    }
}
