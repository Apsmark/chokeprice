// SPDX-License-Identifier: MPL-2.0
//! Isometric ASCII Bevy 0.20 client for Chokeprice.

mod atlas;
mod camera;
mod cli;
mod hud;
mod input;
mod map;
mod net;
mod sim;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bevy::prelude::*;
use bevy::window::WindowResolution;
use bevy_ecs_tilemap::TilemapPlugin;
use lightyear::prelude::client::ClientPlugins;
use lightyear::prelude::server::ServerPlugins;
use net_protocol::{JsonlDesyncLogger, ProtocolPlugin, lightyear_tick_duration};
use sim_core::{PlanetProfile, SimWorld};

#[cfg(feature = "dev-brp")]
use bevy::remote::RemotePlugin;
#[cfg(feature = "dev-brp")]
use bevy_brp_extras::BrpExtrasPlugin;

use crate::camera::CameraControlsPlugin;
use crate::cli::{LaunchMode, ParseCliOutcome, parse_env_args, usage_string};
use crate::hud::HudPlugin;
use crate::input::InputPlugin;
use crate::map::IsometricMapPlugin;
use crate::net::{ClientNetPlugin, SessionMode};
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
    let cli = match parse_env_args() {
        Ok(ParseCliOutcome::Help) => {
            println!("{}", usage_string());
            return ExitCode::SUCCESS;
        }
        Ok(ParseCliOutcome::Run(cli)) => cli,
        Err(err) => {
            eprintln!("Error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let assets_dir = resolve_assets_dir();
    let profile_path = cli
        .planet_path
        .clone()
        .unwrap_or_else(|| assets_dir.join(PLANET_PROFILE_ASSET_PATH));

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

    let initial_peer_label = match &cli.mode {
        LaunchMode::Solo => "solo",
        LaunchMode::Host { name, .. } | LaunchMode::Join { name, .. } => name.as_str(),
    };
    let logger = match JsonlDesyncLogger::from_path_or_env(
        cli.log_role(),
        initial_peer_label,
        cli.debug_jsonl.as_deref(),
    ) {
        Ok(logger) => logger,
        Err(err) => {
            eprintln!("Failed to initialize JSONL desync logger: {err}");
            return ExitCode::FAILURE;
        }
    };

    let sim_world = SimWorld::new(profile);
    let session_mode = SessionMode::from(&cli.mode);
    let window_title = cli.window_title();
    let assets_file_path = assets_dir.to_string_lossy().into_owned();

    let mut app = App::new();

    let default_plugins = DefaultPlugins
        .set(AssetPlugin {
            file_path: assets_file_path,
            ..default()
        })
        .set(WindowPlugin {
            primary_window: Some(Window {
                title: window_title,
                resolution: WindowResolution::new(1280, 720),
                ..default()
            }),
            ..default()
        })
        .set(ImagePlugin::default_nearest());

    #[cfg(feature = "lightyear-debug")]
    let default_plugins = default_plugins.set(lightyear::prelude::lightyear_debug_log_plugin());

    app.insert_resource(ClearColor(CLEAR_COLOR))
        .insert_resource(logger)
        .insert_resource(LocalSimWorld::new(sim_world.clone()))
        .add_plugins((default_plugins, TilemapPlugin));

    let tick_duration = lightyear_tick_duration();
    match &session_mode {
        SessionMode::Solo => {}
        SessionMode::Host { .. } => {
            app.add_plugins((
                ServerPlugins { tick_duration },
                ClientPlugins { tick_duration },
                ProtocolPlugin,
            ));
        }
        SessionMode::Join { .. } => {
            app.add_plugins((ClientPlugins { tick_duration }, ProtocolPlugin));
        }
    }

    app.add_plugins((
        SimPlugin,
        ClientNetPlugin {
            mode: session_mode,
            initial_world: Some(sim_world),
        },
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
