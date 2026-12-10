// SPDX-License-Identifier: MPL-2.0
//! Isometric ASCII Bevy 0.20 client for Chokeprice.

mod atlas;
mod camera;
mod hud;
mod map;
mod terrain;

use std::env;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy::window::WindowResolution;
use bevy_ecs_tilemap::TilemapPlugin;

#[cfg(feature = "dev-brp")]
use bevy::remote::RemotePlugin;
#[cfg(feature = "dev-brp")]
use bevy_brp_extras::BrpExtrasPlugin;

use crate::camera::CameraControlsPlugin;
use crate::hud::HudPlugin;
use crate::map::IsometricMapPlugin;

/// Deep Martian dusk backdrop behind the 64x64 isometric diamond.
const CLEAR_COLOR: Color = Color::srgb(0.08, 0.05, 0.05);

/// Locate the workspace `assets/` directory cleanly across `cargo run`, direct
/// binary execution (e.g. `brp_launch`), and packaged builds.
fn resolve_assets_path() -> String {
    if env::var_os("BEVY_ASSET_ROOT").is_some() {
        return "assets".to_owned();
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
        if has_atlas(&candidate) {
            let resolved = candidate.canonicalize().unwrap_or(candidate);
            return resolved.to_string_lossy().into_owned();
        }
    }

    "../../assets".to_owned()
}

fn has_atlas(dir: &Path) -> bool {
    dir.join(atlas::ATLAS_ASSET_PATH).is_file()
}

fn main() {
    let mut app = App::new();

    app.insert_resource(ClearColor(CLEAR_COLOR)).add_plugins((
        DefaultPlugins
            .set(AssetPlugin {
                file_path: resolve_assets_path(),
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
        CameraControlsPlugin,
        IsometricMapPlugin,
        HudPlugin,
    ));

    #[cfg(feature = "dev-brp")]
    app.add_plugins((RemotePlugin::default(), BrpExtrasPlugin));

    app.run();
}
