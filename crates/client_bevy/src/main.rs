// SPDX-License-Identifier: MPL-2.0
//! Isometric ASCII Bevy 0.20 client for Chokeprice.

mod atlas;
mod camera;
mod hud;
mod input;
mod map;
mod sim;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bevy::prelude::*;
use bevy::window::WindowResolution;
use bevy_ecs_tilemap::TilemapPlugin;
use sim_core::{PlanetProfile, SimWorld};

#[cfg(feature = "dev-brp")]
use bevy::remote::RemotePlugin;
#[cfg(feature = "dev-brp")]
use bevy_brp_extras::BrpExtrasPlugin;

use crate::camera::CameraControlsPlugin;
use crate::hud::HudPlugin;
use crate::input::InputPlugin;
use crate::map::IsometricMapPlugin;
use crate::sim::{LocalSimWorld, PLANET_PROFILE_ASSET_PATH, SimPlugin};

/// Deep Martian dusk backdrop behind the isometric diamond.
const CLEAR_COLOR: Color = Color::srgb(0.08, 0.05, 0.05);

/// Locate the workspace `assets/` directory cleanly across `cargo run`, direct
/// binary execution (e.g. `brp_launch`), and packaged builds.
fn resolve_assets_dir() -> PathBuf {
    if let Some(root) = env::var_os("BEVY_ASSET_ROOT") {
        let candidate = PathBuf::from(root).join("assets");
        if has_required_assets(&candidate) {
            return candidate;
        }
        return PathBuf::from("assets");
    }

    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
        let manifest = PathBuf::from(manifest_dir);
        candidates.push(manifest.join("../../assets"));
        candidates.push(manifest.join("assets"));
    }

    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.join("assets"));
    }

    if let Ok(exe) = env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        candidates.push(exe_dir.join("assets"));
        candidates.push(exe_dir.join("../../assets"));
        candidates.push(exe_dir.join("../../../assets"));
    }

    for candidate in candidates {
        if has_required_assets(&candidate) {
            return candidate.canonicalize().unwrap_or(candidate);
        }
    }

    PathBuf::from("../../assets")
}

fn has_required_assets(dir: &Path) -> bool {
    dir.join(atlas::ATLAS_ASSET_PATH).is_file() && dir.join(PLANET_PROFILE_ASSET_PATH).is_file()
}

fn main() -> ExitCode {
    let assets_dir = resolve_assets_dir();
    let profile_path = assets_dir.join(PLANET_PROFILE_ASSET_PATH);

    let profile = match PlanetProfile::load_from_path(&profile_path) {
        Ok(profile) => profile,
        Err(err) => {
            eprintln!(
                "Failed to load planet profile at {}: {err}",
                profile_path.display()
            );
            return ExitCode::FAILURE;
        }
    };

    let sim_world = SimWorld::new(profile);
    let assets_file_path = assets_dir.to_string_lossy().into_owned();

    let mut app = App::new();

    app.insert_resource(ClearColor(CLEAR_COLOR))
        .insert_resource(LocalSimWorld::new(sim_world))
        .add_plugins((
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets_file_path,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Chokeprice — Mars Isometric ASCII Prototype".to_owned(),
                        resolution: WindowResolution::new(1280, 720),
                        ..default()
                    }),
                    ..default()
                })
                .set(ImagePlugin::default_nearest()),
            TilemapPlugin,
            SimPlugin,
            InputPlugin,
            CameraControlsPlugin,
            IsometricMapPlugin,
            HudPlugin,
        ));

    #[cfg(feature = "dev-brp")]
    app.add_plugins((RemotePlugin::default(), BrpExtrasPlugin));

    app.run();
    ExitCode::SUCCESS
}
