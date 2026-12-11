// SPDX-License-Identifier: MPL-2.0
//! Versioned `UserSettings` persistence (`settings.ron`) and live Bevy 0.20 reactivity.

use core::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use bevy::prelude::*;
use bevy::window::{MonitorSelection, PresentMode, PrimaryWindow, VideoModeSelection, WindowMode};
use net_protocol::sanitize_peer_name;
use serde::{Deserialize, Serialize};
use sim_core::PlayerId;

use crate::camera::CameraTuning;
use crate::paths::UserDirs;
use crate::save_io::{SaveIoError, write_file_atomic};

/// Current `settings.ron` schema version.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Supported windowed resolution presets exposed in Settings UI.
pub const RESOLUTION_PRESETS: &[(u32, u32)] = &[
    (1280, 720),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
];

const MIN_RES_WIDTH: u32 = 640;
const MAX_RES_WIDTH: u32 = 7_680;
const MIN_RES_HEIGHT: u32 = 360;
const MAX_RES_HEIGHT: u32 = 4_320;
const MIN_UI_SCALE_PERCENT: u32 = 50;
const MAX_UI_SCALE_PERCENT: u32 = 200;
const MIN_CAMERA_PERCENT: u32 = 25;
const MAX_CAMERA_PERCENT: u32 = 400;
const MAX_AUTOSAVE_MINS: u32 = 60;

const fn default_schema_version() -> u32 {
    SETTINGS_SCHEMA_VERSION
}

/// Persistent window mode selection mapped cleanly onto Bevy `0.20` [`WindowMode`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowModeSetting {
    #[default]
    Windowed,
    Borderless,
    Fullscreen,
}

impl WindowModeSetting {
    /// Cycle forward (`+1`) or backward (`-1`) across window mode variants.
    #[must_use]
    pub const fn cycle(self, delta: i8) -> Self {
        let all = [Self::Windowed, Self::Borderless, Self::Fullscreen];
        let idx = match self {
            Self::Windowed => 0isize,
            Self::Borderless => 1,
            Self::Fullscreen => 2,
        };
        let next = (idx + if delta < 0 { -1 } else { 1 }).rem_euclid(all.len() as isize) as usize;
        all[next]
    }

    /// Human-readable UI label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Windowed => "Windowed",
            Self::Borderless => "Borderless",
            Self::Fullscreen => "Fullscreen",
        }
    }

    /// Convert to Bevy `0.20.1` [`WindowMode`].
    #[must_use]
    pub const fn to_window_mode(self) -> WindowMode {
        match self {
            Self::Windowed => WindowMode::Windowed,
            Self::Borderless => WindowMode::BorderlessFullscreen(MonitorSelection::Current),
            Self::Fullscreen => {
                WindowMode::Fullscreen(MonitorSelection::Current, VideoModeSelection::Current)
            }
        }
    }
}

/// Display and UI scaling preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplaySettings {
    pub window_mode: WindowModeSetting,
    pub resolution: (u32, u32),
    pub vsync: bool,
    pub ui_scale_percent: u32,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            window_mode: WindowModeSetting::Windowed,
            resolution: (1280, 720),
            vsync: true,
            ui_scale_percent: 100,
        }
    }
}

impl DisplaySettings {
    /// Clamp resolution and UI scale into safe bounds.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.resolution.0 = self.resolution.0.clamp(MIN_RES_WIDTH, MAX_RES_WIDTH);
        self.resolution.1 = self.resolution.1.clamp(MIN_RES_HEIGHT, MAX_RES_HEIGHT);
        self.ui_scale_percent = self
            .ui_scale_percent
            .clamp(MIN_UI_SCALE_PERCENT, MAX_UI_SCALE_PERCENT);
        self
    }

    /// Convert [`Self::vsync`] into Bevy [`PresentMode`].
    #[must_use]
    pub const fn to_present_mode(&self) -> PresentMode {
        if self.vsync {
            PresentMode::AutoVsync
        } else {
            PresentMode::AutoNoVsync
        }
    }

    /// Convert [`Self::ui_scale_percent`] into Bevy [`UiScale`] multiplier.
    #[must_use]
    pub fn ui_scale(&self) -> f32 {
        self.ui_scale_percent as f32 / 100.0
    }
}

/// Camera pan and zoom control preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlSettings {
    pub pan_speed_percent: u32,
    pub zoom_sensitivity_percent: u32,
    pub invert_zoom: bool,
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self {
            pan_speed_percent: 100,
            zoom_sensitivity_percent: 100,
            invert_zoom: false,
        }
    }
}

impl ControlSettings {
    /// Clamp camera multipliers into `[25, 400]` percent.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.pan_speed_percent = self
            .pan_speed_percent
            .clamp(MIN_CAMERA_PERCENT, MAX_CAMERA_PERCENT);
        self.zoom_sensitivity_percent = self
            .zoom_sensitivity_percent
            .clamp(MIN_CAMERA_PERCENT, MAX_CAMERA_PERCENT);
        self
    }
}

/// Persistent multiplayer defaults (consumed by Phase 5 co-op lobby).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MultiplayerSettings {
    pub player_name: String,
    pub default_port: u16,
    pub last_join_addr: String,
}

impl Default for MultiplayerSettings {
    fn default() -> Self {
        Self {
            player_name: "Player".to_owned(),
            default_port: 5000,
            last_join_addr: "127.0.0.1:5000".to_owned(),
        }
    }
}

impl MultiplayerSettings {
    /// Sanitize player name, port, and last join address.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        let cleaned_name = self
            .player_name
            .chars()
            .filter(|ch| !ch.is_control())
            .collect::<String>();
        let trimmed_name = cleaned_name.trim();
        self.player_name = if trimmed_name.is_empty() {
            "Player".to_owned()
        } else {
            sanitize_peer_name(trimmed_name, PlayerId(1))
        };
        if self.default_port == 0 {
            self.default_port = 5000;
        }
        let cleaned_addr: String = self
            .last_join_addr
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(64)
            .collect();
        self.last_join_addr = if cleaned_addr.is_empty() {
            "127.0.0.1:5000".to_owned()
        } else {
            cleaned_addr
        };
        self
    }
}

/// Solo gameplay preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameplaySettings {
    /// Solo autosave cadence in minutes (`0` disables autosave).
    pub autosave_interval_mins: u32,
}

impl Default for GameplaySettings {
    fn default() -> Self {
        Self {
            autosave_interval_mins: 5,
        }
    }
}

impl GameplaySettings {
    /// Clamp autosave cadence to `0..=60` minutes.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.autosave_interval_mins = self.autosave_interval_mins.min(MAX_AUTOSAVE_MINS);
        self
    }
}

/// Audio volume preferences (persisted regardless of whether the `audio` feature is enabled).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub master_volume_percent: u32,
    pub music_volume_percent: u32,
    pub sfx_volume_percent: u32,
    pub muted: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            master_volume_percent: 80,
            music_volume_percent: 70,
            sfx_volume_percent: 85,
            muted: false,
        }
    }
}

impl AudioSettings {
    /// Clamp all volume sliders to `0..=100`.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.master_volume_percent = self.master_volume_percent.min(100);
        self.music_volume_percent = self.music_volume_percent.min(100);
        self.sfx_volume_percent = self.sfx_volume_percent.min(100);
        self
    }
}

/// Persistent client configuration serialized to `<config_dir>/settings.ron`.
#[derive(Resource, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub display: DisplaySettings,
    pub controls: ControlSettings,
    pub multiplayer: MultiplayerSettings,
    pub gameplay: GameplaySettings,
    pub audio: AudioSettings,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            display: DisplaySettings::default(),
            controls: ControlSettings::default(),
            multiplayer: MultiplayerSettings::default(),
            gameplay: GameplaySettings::default(),
            audio: AudioSettings::default(),
        }
    }
}

/// Errors produced when parsing, validating, or saving `settings.ron`.
#[derive(Debug)]
pub enum SettingsError {
    Parse(ron::error::SpannedError),
    UnsupportedSchemaVersion(u32),
    Serialize(ron::Error),
    Io(SaveIoError),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "failed to parse settings RON: {err}"),
            Self::UnsupportedSchemaVersion(version) => {
                write!(f, "unsupported settings schema version: {version}")
            }
            Self::Serialize(err) => write!(f, "failed to serialize settings RON: {err}"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for SettingsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse(err) => Some(err),
            Self::Serialize(err) => Some(err),
            Self::Io(err) => Some(err),
            Self::UnsupportedSchemaVersion(_) => None,
        }
    }
}

impl UserSettings {
    /// Clamp every field to valid bounds and pin `schema_version` to [`SETTINGS_SCHEMA_VERSION`].
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.schema_version = SETTINGS_SCHEMA_VERSION;
        self.display = self.display.sanitized();
        self.controls = self.controls.sanitized();
        self.multiplayer = self.multiplayer.sanitized();
        self.gameplay = self.gameplay.sanitized();
        self.audio = self.audio.sanitized();
        self
    }

    /// Parse RON text into a sanitized [`UserSettings`] instance.
    ///
    /// # Errors
    ///
    /// Returns [`SettingsError::Parse`] on syntax/type errors or
    /// [`SettingsError::UnsupportedSchemaVersion`] if `schema_version > SETTINGS_SCHEMA_VERSION`.
    pub fn from_ron_str(source: &str) -> Result<Self, SettingsError> {
        let parsed: Self = ron::from_str(source).map_err(SettingsError::Parse)?;
        if parsed.schema_version > SETTINGS_SCHEMA_VERSION {
            return Err(SettingsError::UnsupportedSchemaVersion(
                parsed.schema_version,
            ));
        }
        Ok(parsed.sanitized())
    }

    /// Load `path` or fall back to [`UserSettings::default`] without modifying disk files.
    #[must_use]
    pub fn load_or_default(path: &Path) -> Self {
        let source = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                warn!(
                    "Failed to read settings at {} ({err}); using defaults",
                    path.display()
                );
                return Self::default();
            }
        };

        match Self::from_ron_str(&source) {
            Ok(settings) => settings,
            Err(err) => {
                warn!(
                    "Invalid settings at {} ({err}); using defaults without overwriting file",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// Format settings as pretty-printed RON.
    ///
    /// # Errors
    ///
    /// Returns [`SettingsError::Serialize`] if RON serialization fails.
    pub fn to_ron_pretty(&self) -> Result<String, SettingsError> {
        let normalized = self.clone().sanitized();
        let mut pretty = ron::ser::to_string_pretty(&normalized, ron::ser::PrettyConfig::default())
            .map_err(SettingsError::Serialize)?;
        pretty.push('\n');
        Ok(pretty)
    }

    /// Atomically write settings to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`SettingsError`] on serialization or atomic write failure.
    pub fn persist_to_path(&self, path: &Path) -> Result<(), SettingsError> {
        let pretty = self.to_ron_pretty()?;
        write_file_atomic(path, pretty.as_bytes()).map_err(SettingsError::Io)
    }

    /// Atomically write settings to `<config_dir>/settings.ron`.
    ///
    /// # Errors
    ///
    /// Returns [`SettingsError`] on serialization or atomic write failure.
    pub fn persist(&self, dirs: &UserDirs) -> Result<(), SettingsError> {
        self.persist_to_path(&dirs.settings_file())
    }
}

/// Plugin applying [`UserSettings`] reactively to window, UI scale, camera tuning, and audio.
pub struct UserSettingsPlugin;

impl Plugin for UserSettingsPlugin {
    fn build(&self, app: &mut App) {
        if app.world().get_resource::<UserSettings>().is_none() {
            app.init_resource::<UserSettings>();
        }
        if app.world().get_resource::<CameraTuning>().is_none() {
            app.init_resource::<CameraTuning>();
        }

        app.add_systems(
            Update,
            (apply_display_settings, apply_camera_tuning).run_if(resource_changed::<UserSettings>),
        );

        #[cfg(feature = "audio")]
        app.add_systems(
            Update,
            apply_audio_settings.run_if(resource_changed::<UserSettings>),
        );
    }
}

fn apply_display_settings(
    settings: Res<UserSettings>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut ui_scale: Option<ResMut<UiScale>>,
) {
    let target_mode = settings.display.window_mode.to_window_mode();
    let target_present = settings.display.to_present_mode();
    let (res_w, res_h) = settings.display.resolution;

    for mut window in &mut windows {
        if window.mode != target_mode {
            window.mode = target_mode;
        }
        if window.present_mode != target_present {
            window.present_mode = target_present;
        }
        if settings.display.window_mode == WindowModeSetting::Windowed {
            let target_w = res_w as f32;
            let target_h = res_h as f32;
            if (window.resolution.width() - target_w).abs() > 0.5
                || (window.resolution.height() - target_h).abs() > 0.5
            {
                window.resolution.set(target_w, target_h);
            }
        }
    }

    if let Some(ref mut scale) = ui_scale {
        let target_scale = settings.display.ui_scale();
        if (scale.0 - target_scale).abs() > f32::EPSILON {
            scale.0 = target_scale;
        }
    }
}

fn apply_camera_tuning(settings: Res<UserSettings>, mut tuning: ResMut<CameraTuning>) {
    let next = CameraTuning {
        pan_speed_mult: settings.controls.pan_speed_percent as f32 / 100.0,
        zoom_sensitivity: settings.controls.zoom_sensitivity_percent as f32 / 100.0,
        invert_zoom: settings.controls.invert_zoom,
    };
    if *tuning != next {
        *tuning = next;
    }
}

#[cfg(feature = "audio")]
fn apply_audio_settings(
    settings: Res<UserSettings>,
    mut global_volume: Option<ResMut<bevy::audio::GlobalVolume>>,
) {
    let Some(ref mut gv) = global_volume else {
        return;
    };
    let linear = if settings.audio.muted {
        0.0
    } else {
        settings.audio.master_volume_percent as f32 / 100.0
    };
    gv.volume = bevy::audio::Volume::Linear(linear);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "chokeprice_settings_{label}_{}_{seq}",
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

    #[test]
    fn settings_ron_round_trip_preserves_every_field() {
        let original = UserSettings {
            schema_version: SETTINGS_SCHEMA_VERSION,
            display: DisplaySettings {
                window_mode: WindowModeSetting::Borderless,
                resolution: (1920, 1080),
                vsync: false,
                ui_scale_percent: 125,
            },
            controls: ControlSettings {
                pan_speed_percent: 150,
                zoom_sensitivity_percent: 75,
                invert_zoom: true,
            },
            multiplayer: MultiplayerSettings {
                player_name: "ApsmarkLead".to_owned(),
                default_port: 6123,
                last_join_addr: "192.168.1.42:6123".to_owned(),
            },
            gameplay: GameplaySettings {
                autosave_interval_mins: 10,
            },
            audio: AudioSettings {
                master_volume_percent: 60,
                music_volume_percent: 40,
                sfx_volume_percent: 95,
                muted: true,
            },
        };

        let pretty = original.to_ron_pretty().expect("serialize pretty");
        let parsed = UserSettings::from_ron_str(&pretty).expect("parse round-trip");
        assert_eq!(parsed, original);
    }

    #[test]
    fn partial_or_malformed_ron_falls_back_and_out_of_range_values_clamp() {
        let temp = TempDirGuard::new("fallback");

        let partial = r#"
            (
                display: (
                    vsync: false,
                    ui_scale_percent: 999,
                    resolution: (100, 99999),
                ),
                controls: (
                    pan_speed_percent: 1,
                ),
                gameplay: (
                    autosave_interval_mins: 999,
                ),
                audio: (
                    master_volume_percent: 250,
                ),
            )
        "#;
        let parsed = UserSettings::from_ron_str(partial).expect("partial RON parses");
        assert_eq!(parsed.schema_version, SETTINGS_SCHEMA_VERSION);
        assert!(!parsed.display.vsync);
        assert_eq!(parsed.display.ui_scale_percent, MAX_UI_SCALE_PERCENT);
        assert_eq!(parsed.display.resolution, (MIN_RES_WIDTH, MAX_RES_HEIGHT));
        assert_eq!(parsed.controls.pan_speed_percent, MIN_CAMERA_PERCENT);
        assert_eq!(parsed.gameplay.autosave_interval_mins, MAX_AUTOSAVE_MINS);
        assert_eq!(parsed.audio.master_volume_percent, 100);
        // Unspecified fields retain defaults.
        assert_eq!(parsed.display.window_mode, WindowModeSetting::Windowed);
        assert_eq!(parsed.multiplayer, MultiplayerSettings::default());

        let bad_path = temp.path().join("settings.ron");
        fs::write(&bad_path, "{{{ broken ron").expect("write bad ron");
        assert_eq!(
            UserSettings::load_or_default(&bad_path),
            UserSettings::default()
        );

        let missing_path = temp.path().join("does_not_exist.ron");
        assert_eq!(
            UserSettings::load_or_default(&missing_path),
            UserSettings::default()
        );
    }

    #[test]
    fn future_schema_version_uses_defaults_without_overwriting_file() {
        let temp = TempDirGuard::new("future_schema");
        let path = temp.path().join("settings.ron");
        let future_ron = "(schema_version: 99, display: (vsync: false))\n";
        fs::write(&path, future_ron).expect("write future ron");

        let loaded = UserSettings::load_or_default(&path);
        assert_eq!(loaded, UserSettings::default());
        assert_eq!(
            fs::read_to_string(&path).expect("file still intact"),
            future_ron
        );
    }

    #[test]
    fn persist_is_atomic_and_reset_restores_defaults() {
        let temp = TempDirGuard::new("persist");
        let dirs = UserDirs {
            config_dir: temp.path().join("config"),
            saves_dir: temp.path().join("saves"),
            mods_dir: temp.path().join("mods"),
        };

        let custom = UserSettings {
            display: DisplaySettings {
                window_mode: WindowModeSetting::Fullscreen,
                resolution: (2560, 1440),
                vsync: false,
                ui_scale_percent: 125,
            },
            ..UserSettings::default()
        };
        custom.persist(&dirs).expect("persist custom");
        assert!(dirs.settings_file().is_file());
        assert!(!dirs.config_dir.join("settings.ron.tmp").exists());
        assert_eq!(UserSettings::load_or_default(&dirs.settings_file()), custom);

        let reset = UserSettings::default();
        reset.persist(&dirs).expect("persist reset");
        assert_eq!(UserSettings::load_or_default(&dirs.settings_file()), reset);
    }

    #[test]
    fn display_settings_map_to_window_mode_present_mode_and_ui_scale() {
        assert_eq!(
            WindowModeSetting::Windowed.to_window_mode(),
            WindowMode::Windowed
        );
        assert_eq!(
            WindowModeSetting::Borderless.to_window_mode(),
            WindowMode::BorderlessFullscreen(MonitorSelection::Current)
        );
        assert_eq!(
            WindowModeSetting::Fullscreen.to_window_mode(),
            WindowMode::Fullscreen(MonitorSelection::Current, VideoModeSelection::Current)
        );

        let vsync_on = DisplaySettings {
            vsync: true,
            ui_scale_percent: 125,
            ..DisplaySettings::default()
        };
        assert_eq!(vsync_on.to_present_mode(), PresentMode::AutoVsync);
        assert!((vsync_on.ui_scale() - 1.25).abs() < f32::EPSILON);

        let vsync_off = DisplaySettings {
            vsync: false,
            ..DisplaySettings::default()
        };
        assert_eq!(vsync_off.to_present_mode(), PresentMode::AutoNoVsync);
    }

    #[test]
    fn apply_updates_primary_window_and_ui_scale_without_restart() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(UiScale(1.0))
            .insert_resource(UserSettings {
                display: DisplaySettings {
                    window_mode: WindowModeSetting::Borderless,
                    resolution: (1920, 1080),
                    vsync: false,
                    ui_scale_percent: 125,
                },
                controls: ControlSettings {
                    pan_speed_percent: 150,
                    zoom_sensitivity_percent: 200,
                    invert_zoom: true,
                },
                ..UserSettings::default()
            })
            .add_plugins(UserSettingsPlugin);

        let win_entity = app
            .world_mut()
            .spawn((
                PrimaryWindow,
                Window {
                    resolution: bevy::window::WindowResolution::new(1280, 720),
                    ..default()
                },
            ))
            .id();

        app.finish();
        app.cleanup();
        app.update();

        let win = app
            .world()
            .get::<Window>(win_entity)
            .expect("window exists");
        assert_eq!(
            win.mode,
            WindowMode::BorderlessFullscreen(MonitorSelection::Current)
        );
        assert_eq!(win.present_mode, PresentMode::AutoNoVsync);
        assert!((app.world().resource::<UiScale>().0 - 1.25).abs() < f32::EPSILON);

        let tuning = *app.world().resource::<CameraTuning>();
        assert!((tuning.pan_speed_mult - 1.5).abs() < f32::EPSILON);
        assert!((tuning.zoom_sensitivity - 2.0).abs() < f32::EPSILON);
        assert!(tuning.invert_zoom);

        // Live mutation to Windowed 1600x900 updates PrimaryWindow immediately.
        {
            let mut s = app.world_mut().resource_mut::<UserSettings>();
            s.display.window_mode = WindowModeSetting::Windowed;
            s.display.resolution = (1600, 900);
            s.display.vsync = true;
            s.display.ui_scale_percent = 100;
        }
        app.update();

        let win = app
            .world()
            .get::<Window>(win_entity)
            .expect("window exists");
        assert_eq!(win.mode, WindowMode::Windowed);
        assert_eq!(win.present_mode, PresentMode::AutoVsync);
        assert!((win.resolution.width() - 1600.0).abs() < 0.5);
        assert!((win.resolution.height() - 900.0).abs() < 0.5);
        assert!((app.world().resource::<UiScale>().0 - 1.0).abs() < f32::EPSILON);
    }

    #[cfg(feature = "audio")]
    #[test]
    fn audio_settings_drive_global_volume() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::audio::GlobalVolume::default())
            .insert_resource(UserSettings {
                audio: AudioSettings {
                    master_volume_percent: 50,
                    muted: false,
                    ..AudioSettings::default()
                },
                ..UserSettings::default()
            })
            .add_plugins(UserSettingsPlugin);

        app.finish();
        app.cleanup();
        app.update();

        assert_eq!(
            app.world().resource::<bevy::audio::GlobalVolume>().volume,
            bevy::audio::Volume::Linear(0.5)
        );

        app.world_mut().resource_mut::<UserSettings>().audio.muted = true;
        app.update();

        assert_eq!(
            app.world().resource::<bevy::audio::GlobalVolume>().volume,
            bevy::audio::Volume::Linear(0.0)
        );
    }
}
