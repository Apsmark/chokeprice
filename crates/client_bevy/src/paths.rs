// SPDX-License-Identifier: MPL-2.0
//! Cross-platform user directory resolution (`config_dir`, `saves_dir`, `mods_dir`) with zero extra crates.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use bevy::prelude::*;

const APP_DIR_UNIX: &str = "chokeprice";
const APP_DIR_TITLE: &str = "Chokeprice";
const FALLBACK_DIR_NAME: &str = "chokeprice_data";

/// Target OS family for deterministic directory resolution and unit testing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
    Other,
}

impl Platform {
    /// Detect the compiled target platform.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }
}

/// Resolved user-writable directories for persistent settings, `.cpsave` files, and mods.
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct UserDirs {
    pub config_dir: PathBuf,
    pub saves_dir: PathBuf,
    pub mods_dir: PathBuf,
}

impl UserDirs {
    /// Resolve user directories from the live process environment and working directory.
    #[must_use]
    pub fn resolve_current() -> Self {
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        resolve_user_dirs(Platform::current(), |key| env::var_os(key), &cwd)
    }

    /// Path to the persistent `settings.ron` configuration file.
    #[must_use]
    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.ron")
    }

    /// Path to the persistent `mods_enabled.ron` load-order file (consumed in Phase 6).
    #[allow(dead_code)]
    #[must_use]
    pub fn mods_enabled_file(&self) -> PathBuf {
        self.config_dir.join("mods_enabled.ron")
    }
}

fn non_empty_env(env: &impl Fn(&str) -> Option<OsString>, key: &str) -> Option<OsString> {
    env(key).filter(|val| !val.is_empty())
}

fn absolute_env_path(env: &impl Fn(&str) -> Option<OsString>, key: &str) -> Option<PathBuf> {
    let val = non_empty_env(env, key)?;
    let path = PathBuf::from(val);
    path.is_absolute().then_some(path)
}

/// Pure, side-effect-free directory resolver without creating directories on disk.
#[must_use]
pub fn resolve_user_dirs(
    platform: Platform,
    env: impl Fn(&str) -> Option<OsString>,
    cwd: &Path,
) -> UserDirs {
    if let Some(override_root) = non_empty_env(&env, "CHOKEPRICE_DATA_DIR") {
        let root = PathBuf::from(override_root);
        return UserDirs {
            config_dir: root.join("config"),
            saves_dir: root.join("saves"),
            mods_dir: root.join("mods"),
        };
    }

    let fallback_root = cwd.join(FALLBACK_DIR_NAME);

    match platform {
        Platform::Linux | Platform::Other => {
            let home = non_empty_env(&env, "HOME").map(PathBuf::from);
            let config_dir = absolute_env_path(&env, "XDG_CONFIG_HOME")
                .map(|p| p.join(APP_DIR_UNIX))
                .or_else(|| home.as_ref().map(|h| h.join(".config").join(APP_DIR_UNIX)))
                .unwrap_or_else(|| fallback_root.join("config"));
            let data_root = absolute_env_path(&env, "XDG_DATA_HOME")
                .map(|p| p.join(APP_DIR_UNIX))
                .or_else(|| {
                    home.as_ref()
                        .map(|h| h.join(".local/share").join(APP_DIR_UNIX))
                })
                .unwrap_or(fallback_root);
            UserDirs {
                config_dir,
                saves_dir: data_root.join("saves"),
                mods_dir: data_root.join("mods"),
            }
        }
        Platform::Windows => {
            let app_root = non_empty_env(&env, "APPDATA")
                .map(|p| PathBuf::from(p).join(APP_DIR_TITLE))
                .or_else(|| {
                    non_empty_env(&env, "USERPROFILE")
                        .map(|h| PathBuf::from(h).join("AppData/Roaming").join(APP_DIR_TITLE))
                });
            match app_root {
                Some(root) => UserDirs {
                    config_dir: root.clone(),
                    saves_dir: root.join("saves"),
                    mods_dir: root.join("mods"),
                },
                None => UserDirs {
                    config_dir: fallback_root.join("config"),
                    saves_dir: fallback_root.join("saves"),
                    mods_dir: fallback_root.join("mods"),
                },
            }
        }
        Platform::MacOs => {
            let app_root = non_empty_env(&env, "HOME").map(|h| {
                PathBuf::from(h)
                    .join("Library/Application Support")
                    .join(APP_DIR_TITLE)
            });
            match app_root {
                Some(root) => UserDirs {
                    config_dir: root.clone(),
                    saves_dir: root.join("saves"),
                    mods_dir: root.join("mods"),
                },
                None => UserDirs {
                    config_dir: fallback_root.join("config"),
                    saves_dir: fallback_root.join("saves"),
                    mods_dir: fallback_root.join("mods"),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |key| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn linux_prefers_absolute_xdg_vars_then_home_dot_dirs() {
        let cwd = Path::new("/tmp/work");

        let with_xdg = resolve_user_dirs(
            Platform::Linux,
            fake_env(&[
                ("HOME", "/home/alice"),
                ("XDG_CONFIG_HOME", "/var/opt/cfg"),
                ("XDG_DATA_HOME", "/var/opt/data"),
            ]),
            cwd,
        );
        assert_eq!(
            with_xdg.config_dir,
            PathBuf::from("/var/opt/cfg/chokeprice")
        );
        assert_eq!(
            with_xdg.saves_dir,
            PathBuf::from("/var/opt/data/chokeprice/saves")
        );
        assert_eq!(
            with_xdg.mods_dir,
            PathBuf::from("/var/opt/data/chokeprice/mods")
        );
        assert_eq!(
            with_xdg.settings_file(),
            PathBuf::from("/var/opt/cfg/chokeprice/settings.ron")
        );
        assert_eq!(
            with_xdg.mods_enabled_file(),
            PathBuf::from("/var/opt/cfg/chokeprice/mods_enabled.ron")
        );

        let home_only =
            resolve_user_dirs(Platform::Linux, fake_env(&[("HOME", "/home/alice")]), cwd);
        assert_eq!(
            home_only.config_dir,
            PathBuf::from("/home/alice/.config/chokeprice")
        );
        assert_eq!(
            home_only.saves_dir,
            PathBuf::from("/home/alice/.local/share/chokeprice/saves")
        );
        assert_eq!(
            home_only.mods_dir,
            PathBuf::from("/home/alice/.local/share/chokeprice/mods")
        );
    }

    #[test]
    fn relative_xdg_values_are_ignored_per_spec() {
        let cwd = Path::new("/tmp/work");
        let resolved = resolve_user_dirs(
            Platform::Linux,
            fake_env(&[
                ("HOME", "/home/alice"),
                ("XDG_CONFIG_HOME", "relative/cfg"),
                ("XDG_DATA_HOME", "./relative_data"),
            ]),
            cwd,
        );
        assert_eq!(
            resolved.config_dir,
            PathBuf::from("/home/alice/.config/chokeprice")
        );
        assert_eq!(
            resolved.saves_dir,
            PathBuf::from("/home/alice/.local/share/chokeprice/saves")
        );
    }

    #[test]
    fn windows_uses_appdata_and_macos_uses_library_application_support() {
        let cwd = Path::new("/tmp/work");
        let win = resolve_user_dirs(
            Platform::Windows,
            fake_env(&[("APPDATA", r"C:\Users\Alice\AppData\Roaming")]),
            cwd,
        );
        assert_eq!(
            win.config_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Roaming").join("Chokeprice")
        );
        assert_eq!(
            win.saves_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Roaming")
                .join("Chokeprice")
                .join("saves")
        );
        assert_eq!(
            win.mods_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Roaming")
                .join("Chokeprice")
                .join("mods")
        );

        let mac = resolve_user_dirs(Platform::MacOs, fake_env(&[("HOME", "/Users/alice")]), cwd);
        assert_eq!(
            mac.config_dir,
            PathBuf::from("/Users/alice/Library/Application Support/Chokeprice")
        );
        assert_eq!(
            mac.saves_dir,
            PathBuf::from("/Users/alice/Library/Application Support/Chokeprice/saves")
        );
        assert_eq!(
            mac.mods_dir,
            PathBuf::from("/Users/alice/Library/Application Support/Chokeprice/mods")
        );
    }

    #[test]
    fn chokeprice_data_dir_override_wins_on_every_platform() {
        let cwd = Path::new("/tmp/work");
        for platform in [
            Platform::Linux,
            Platform::Windows,
            Platform::MacOs,
            Platform::Other,
        ] {
            let resolved = resolve_user_dirs(
                platform,
                fake_env(&[
                    ("CHOKEPRICE_DATA_DIR", "/tmp/chokeprice-smoke"),
                    ("HOME", "/home/alice"),
                    ("APPDATA", r"C:\Ignored"),
                ]),
                cwd,
            );
            assert_eq!(
                resolved.config_dir,
                PathBuf::from("/tmp/chokeprice-smoke/config")
            );
            assert_eq!(
                resolved.saves_dir,
                PathBuf::from("/tmp/chokeprice-smoke/saves")
            );
            assert_eq!(
                resolved.mods_dir,
                PathBuf::from("/tmp/chokeprice-smoke/mods")
            );
        }
    }

    #[test]
    fn missing_home_and_vars_fall_back_to_portable_local_dir() {
        let cwd = Path::new("/tmp/portable_run");
        for platform in [
            Platform::Linux,
            Platform::Windows,
            Platform::MacOs,
            Platform::Other,
        ] {
            let resolved = resolve_user_dirs(platform, fake_env(&[]), cwd);
            assert_eq!(
                resolved.config_dir,
                PathBuf::from("/tmp/portable_run/chokeprice_data/config")
            );
            assert_eq!(
                resolved.saves_dir,
                PathBuf::from("/tmp/portable_run/chokeprice_data/saves")
            );
            assert_eq!(
                resolved.mods_dir,
                PathBuf::from("/tmp/portable_run/chokeprice_data/mods")
            );
        }
    }
}
