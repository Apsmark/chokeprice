// SPDX-License-Identifier: MPL-2.0
//! Isometric ASCII Bevy 0.20 client for Chokeprice.

mod atlas;
mod camera;
mod cli;
mod hud;
mod input;
mod map;
mod mods;
mod net;
mod paths;
mod save_io;
mod settings;
mod sim;
mod state;
mod ui;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bevy::prelude::*;
use bevy::window::WindowResolution;
use bevy_ecs_tilemap::TilemapPlugin;
use lightyear::prelude::client::ClientPlugins;
use lightyear::prelude::server::ServerPlugins;
use net_protocol::{JsonlDesyncLogger, ProtocolPlugin, lightyear_tick_duration};
use server_headless::AuthoritativeServerPlugin;
use sim_core::PlanetProfile;

#[cfg(feature = "dev-brp")]
use bevy::remote::RemotePlugin;
#[cfg(feature = "dev-brp")]
use bevy_brp_extras::BrpExtrasPlugin;

use crate::camera::CameraControlsPlugin;
use crate::cli::{LaunchMode, ParseCliOutcome, parse_env_args, usage_string};
use crate::hud::HudPlugin;
use crate::input::InputPlugin;
use crate::map::IsometricMapPlugin;
use crate::mods::{
    DevModsDir, ModPlugin, ModRegistry, resolve_mod_roots, resolve_workspace_dev_mods_dir,
};
use crate::net::ClientNetPlugin;
use crate::paths::UserDirs;
use crate::save_io::PersistencePlugin;
use crate::settings::{UserSettings, UserSettingsPlugin};
use crate::sim::{LocalSimWorld, PLANET_PROFILE_ASSET_PATH, SimPlugin};
use crate::state::{ActiveSessionConfig, AppState, StatePlugin};
use crate::ui::{AssetsRootDir, MenuUiPlugin, SavesRootDir};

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

pub(crate) fn configure_client_gameplay_app(
    app: &mut App,
    initial_state: AppState,
    session_config: ActiveSessionConfig,
    logger: JsonlDesyncLogger,
) {
    let initial_world = session_config.build_world();
    let tick_duration = lightyear_tick_duration();

    app.insert_resource(logger)
        .insert_resource(LocalSimWorld::new(initial_world))
        .insert_resource(session_config)
        .add_plugins((
            ServerPlugins { tick_duration },
            ClientPlugins { tick_duration },
            ProtocolPlugin,
            AuthoritativeServerPlugin,
            StatePlugin { initial_state },
            SimPlugin,
            PersistencePlugin,
            UserSettingsPlugin,
            ClientNetPlugin,
            InputPlugin,
            CameraControlsPlugin,
            IsometricMapPlugin,
            HudPlugin,
            ModPlugin,
            MenuUiPlugin,
        ));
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
    let default_profile_path = cli
        .planet_path
        .clone()
        .unwrap_or_else(|| assets_dir.join(PLANET_PROFILE_ASSET_PATH));

    let default_profile = match PlanetProfile::load_from_path(&default_profile_path) {
        Ok(profile) => profile,
        Err(err) => {
            eprintln!(
                "Failed to load planet profile at {}: {err}",
                default_profile_path.display()
            );
            return ExitCode::FAILURE;
        }
    };

    let user_dirs = UserDirs::resolve_current();
    let dev_mods_dir = DevModsDir(resolve_workspace_dev_mods_dir(&assets_dir));
    let mod_roots = resolve_mod_roots(None, Some(&user_dirs), Some(&dev_mods_dir));
    let (mod_registry, mod_theme) = ModRegistry::load_from_dirs(
        &assets_dir,
        &mod_roots,
        Some(&user_dirs.mods_enabled_file()),
    );
    for warning in mod_registry.last_warnings() {
        warn!("{warning}");
    }

    let loaded_save = if let Some(load_path) = &cli.load_path {
        match crate::save_io::load_save_from_path(load_path, mod_registry.active_stamps()) {
            Ok((header, world, mod_warning)) => {
                if let Some(warning) = mod_warning {
                    eprintln!("Warning: {}", warning.message);
                    warn!("{}", warning.message);
                }
                Some((header, world))
            }
            Err(err) => {
                eprintln!("Failed to load save file at {}: {err}", load_path.display());
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    if let LaunchMode::Host { bind_addr, .. } = &cli.mode
        && let Err(err) = server_headless::check_udp_port_bindable(*bind_addr)
    {
        eprintln!("Failed to bind UDP host socket at {bind_addr}: {err}");
        return ExitCode::FAILURE;
    }

    let initial_peer_label = match &cli.mode {
        LaunchMode::MainMenu | LaunchMode::Solo => "solo",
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

    let initial_state = match &cli.mode {
        LaunchMode::MainMenu => AppState::MainMenu,
        LaunchMode::Solo | LaunchMode::Host { .. } => AppState::InGame,
        LaunchMode::Join { .. } => AppState::Connecting,
    };
    let active_ruleset = mod_registry.merged_ruleset();
    let active_mod_hash = mod_registry.mod_set_hash();
    let session_config = match (&cli.mode, loaded_save) {
        (LaunchMode::MainMenu | LaunchMode::Solo, Some((_header, world))) => {
            let mut cfg = ActiveSessionConfig::solo_world(default_profile, world);
            cfg.required_mod_set_hash = active_mod_hash;
            cfg
        }
        (LaunchMode::MainMenu | LaunchMode::Solo, None) => {
            ActiveSessionConfig::solo_profile_with_mods(
                default_profile,
                active_ruleset,
                active_mod_hash,
            )
        }
        (LaunchMode::Host { bind_addr, name }, Some((header, world))) => {
            let mod_hash = sim_core::compute_mod_set_hash(&header.active_mods);
            ActiveSessionConfig::host_world(
                default_profile,
                world,
                *bind_addr,
                name.clone(),
                mod_hash,
            )
        }
        (LaunchMode::Host { bind_addr, name }, None) => {
            ActiveSessionConfig::host_profile_with_mods(
                default_profile,
                *bind_addr,
                name.clone(),
                active_ruleset,
                active_mod_hash,
            )
        }
        (
            LaunchMode::Join {
                server_addr,
                name,
                client_id,
            },
            _,
        ) => ActiveSessionConfig::join_with_mods(
            default_profile,
            *server_addr,
            name.clone(),
            *client_id,
            active_mod_hash,
        ),
    };
    let window_title = cli.window_title();
    let assets_file_path = assets_dir.to_string_lossy().into_owned();
    let user_settings = UserSettings::load_or_default(&user_dirs.settings_file());
    let (res_w, res_h) = user_settings.display.resolution;

    let mut app = App::new();

    let default_plugins = DefaultPlugins
        .set(AssetPlugin {
            file_path: assets_file_path,
            ..default()
        })
        .set(WindowPlugin {
            primary_window: Some(Window {
                title: window_title,
                mode: user_settings.display.window_mode.to_window_mode(),
                present_mode: user_settings.display.to_present_mode(),
                resolution: WindowResolution::new(res_w, res_h),
                ..default()
            }),
            ..default()
        })
        .set(ImagePlugin::default_nearest());

    #[cfg(feature = "lightyear-debug")]
    let default_plugins = default_plugins.set(lightyear::prelude::lightyear_debug_log_plugin());

    app.insert_resource(ClearColor(CLEAR_COLOR))
        .insert_resource(AssetsRootDir(assets_dir))
        .insert_resource(SavesRootDir(user_dirs.saves_dir.clone()))
        .insert_resource(user_dirs)
        .insert_resource(dev_mods_dir)
        .insert_resource(mod_registry)
        .insert_resource(mod_theme)
        .insert_resource(user_settings)
        .add_plugins((default_plugins, TilemapPlugin));

    configure_client_gameplay_app(&mut app, initial_state, session_config, logger);

    #[cfg(feature = "dev-brp")]
    app.add_plugins((RemotePlugin::default(), BrpExtrasPlugin));

    app.run();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::Duration;

    use bevy::ecs::observer::Observer;
    use bevy::ecs::resource::IsResource;
    use bevy::state::app::StatesPlugin;
    use bevy::time::TimeUpdateStrategy;
    use bevy_ecs_tilemap::prelude::TilePos;
    use lightyear::connection::network_topology::{NetworkTopology, NetworkingMetadata};
    use lightyear::prelude::server::{ClientOf, Server};
    use lightyear::prelude::{Client, LocalAddr};
    use net_protocol::DesyncLogRole;
    use server_headless::{AuthoritativeSimWorld, ConnectedPeerRegistry};
    use sim_core::{BuildingKind, PlayerCommand, PlayerId};

    use crate::camera::MainCamera;
    use crate::hud::{StatusBarRoot, ToastRoot, TopBarRoot};
    use crate::map::{
        BuildingLayer, BuildingLayerMirror, HoveredTile, OverlayLayer, OverlayLayerMirror,
        PeerLabelEntities, TerrainLayer, TerrainLayerEpoch,
    };
    use crate::net::{NetSessionState, SessionMode};
    use crate::sim::{HudToast, PendingCommands};
    use crate::state::{MenuScreen, PlayState};
    use crate::ui::connecting::ConnectingScreenRoot;
    use crate::ui::main_menu::{
        AboutMenuRoot, MainMenuRoot, ModsMenuRoot, MultiplayerMenuRoot, NewGameMenuRoot,
    };
    use crate::ui::pause_menu::PauseMenuRoot;
    use crate::ui::save_browser::{LoadGameMenuRoot, PauseLoadPanelRoot, PauseSavePanelRoot};
    use crate::ui::settings_menu::SettingsMenuRoot;

    fn test_profile() -> PlanetProfile {
        PlanetProfile {
            id: "test_mars".to_owned(),
            name: "Test Mars".to_owned(),
            width: 16,
            height: 16,
            seed: 42,
            iron_density_milli: 1_000,
            silicon_density_milli: 800,
            solar_efficiency_milli: 900,
            starting_credits_milli: 2_000_000,
        }
    }

    fn build_headless_client_app(profile: PlanetProfile) -> App {
        let mut app = App::new();
        let assets_dir = resolve_assets_dir();
        let assets_file_path = assets_dir.to_string_lossy().into_owned();
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            AssetPlugin {
                file_path: assets_file_path,
                ..default()
            },
            bevy::input::InputPlugin,
        ))
        .init_asset::<Image>()
        .insert_resource(AssetsRootDir(assets_dir))
        .insert_resource(SavesRootDir(
            std::env::temp_dir().join("chokeprice_headless_test_no_saves"),
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            100,
        )));

        let session_config = ActiveSessionConfig::solo_profile(profile);
        let logger = JsonlDesyncLogger::disabled(DesyncLogRole::Host, "test");
        configure_client_gameplay_app(&mut app, AppState::MainMenu, session_config, logger);
        app.finish();
        app.cleanup();
        app
    }

    fn non_resource_entities(app: &mut App) -> Vec<Entity> {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, Without<IsResource>>();
        q.iter(app.world()).collect()
    }

    fn persistent_baseline_entities(app: &mut App) -> Vec<Entity> {
        let mut q = app.world_mut().query_filtered::<
            Entity,
            (Without<IsResource>, Or<(With<MainCamera>, With<Observer>)>),
        >();
        let mut entities: Vec<Entity> = q.iter(app.world()).collect();
        entities.sort();
        entities
    }

    fn is_descendant_of(world: &World, mut entity: Entity, root: Entity) -> bool {
        if entity == root {
            return true;
        }
        while let Some(child_of) = world.get::<ChildOf>(entity) {
            let parent = child_of.parent();
            if parent == root {
                return true;
            }
            entity = parent;
        }
        false
    }

    fn active_resource_names(app: &mut App) -> Vec<String> {
        let mut q = app.world_mut().query_filtered::<Entity, With<IsResource>>();
        let entities: Vec<Entity> = q.iter(app.world()).collect();
        let mut names = Vec::new();
        for entity in entities {
            let component_names: Vec<String> = app
                .world()
                .inspect_entity(entity)
                .expect("resource entity exists")
                .map(|(_, info)| info.name().to_string())
                .filter(|name| name != "bevy_ecs::resource::IsResource")
                .collect();
            if !component_names.is_empty() {
                names.push(component_names.join(","));
            }
        }
        names.sort();
        names
    }

    fn count_with<C: Component>(app: &mut App) -> usize {
        app.world_mut()
            .query_filtered::<(), With<C>>()
            .iter(app.world())
            .count()
    }

    fn assert_clean_main_menu(
        app: &mut App,
        expected_camera: Entity,
        baseline_persistent: &[Entity],
        expected_menu_entity_count: usize,
    ) {
        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::MainMenu
        );
        assert_eq!(
            app.world().resource::<State<MenuScreen>>().get(),
            &MenuScreen::Home
        );
        assert!(app.world().get_resource::<State<PlayState>>().is_none());

        // Persistent MainCamera + registered Bevy/Lightyear Observer entities match baseline identically.
        let mut current_persistent = persistent_baseline_entities(app);
        current_persistent.sort();
        assert_eq!(current_persistent.as_slice(), baseline_persistent);
        assert!(current_persistent.contains(&expected_camera));

        // Exactly one MainMenuRoot exists, zero sub-screens or pause overlays, and every other
        // non-resource entity belongs to MainMenuRoot's UI tree.
        assert_eq!(count_with::<MainMenuRoot>(app), 1);
        assert_eq!(count_with::<NewGameMenuRoot>(app), 0);
        assert_eq!(count_with::<LoadGameMenuRoot>(app), 0);
        assert_eq!(count_with::<SettingsMenuRoot>(app), 0);
        assert_eq!(count_with::<AboutMenuRoot>(app), 0);
        assert_eq!(count_with::<MultiplayerMenuRoot>(app), 0);
        assert_eq!(count_with::<ConnectingScreenRoot>(app), 0);
        assert_eq!(count_with::<ModsMenuRoot>(app), 0);
        assert_eq!(count_with::<PauseMenuRoot>(app), 0);
        assert_eq!(count_with::<PauseSavePanelRoot>(app), 0);
        assert_eq!(count_with::<PauseLoadPanelRoot>(app), 0);

        let menu_root = app
            .world_mut()
            .query_filtered::<Entity, With<MainMenuRoot>>()
            .single(app.world())
            .expect("single MainMenuRoot");
        let current_non_resource = non_resource_entities(app);
        let mut menu_tree_count = 0usize;
        for entity in current_non_resource {
            if baseline_persistent.contains(&entity) {
                continue;
            }
            assert!(
                is_descendant_of(app.world(), entity, menu_root),
                "unexpected leaked non-menu entity {entity:?}"
            );
            menu_tree_count += 1;
        }
        assert_eq!(menu_tree_count, expected_menu_entity_count);

        // Verify zero duplicate active resources on IsResource entities.
        let res_names = active_resource_names(app);
        let unique_res: std::collections::BTreeSet<&str> =
            res_names.iter().map(String::as_str).collect();
        assert_eq!(
            res_names.len(),
            unique_res.len(),
            "duplicate IsResource entries detected: {res_names:?}"
        );

        // Zero leaked tilemap/HUD/network entities or server state.
        assert_eq!(count_with::<TerrainLayer>(app), 0);
        assert_eq!(count_with::<BuildingLayer>(app), 0);
        assert_eq!(count_with::<OverlayLayer>(app), 0);
        assert_eq!(count_with::<TilePos>(app), 0);
        assert_eq!(count_with::<TopBarRoot>(app), 0);
        assert_eq!(count_with::<ToastRoot>(app), 0);
        assert_eq!(count_with::<StatusBarRoot>(app), 0);
        assert_eq!(count_with::<Server>(app), 0);
        assert_eq!(count_with::<Client>(app), 0);
        assert_eq!(count_with::<ClientOf>(app), 0);

        assert!(
            app.world()
                .get_resource::<AuthoritativeSimWorld>()
                .is_none()
        );
        assert!(app.world().resource::<ConnectedPeerRegistry>().is_empty());
        assert!(
            app.world()
                .resource::<NetworkingMetadata>()
                .peer_map
                .is_empty()
        );
        assert_eq!(
            app.world().resource::<NetworkingMetadata>().mode,
            NetworkTopology::Undefined
        );

        assert_eq!(app.world().resource::<TerrainLayerEpoch>().0, 0);
        assert!(app.world().resource::<BuildingLayerMirror>().0.is_empty());
        assert!(app.world().resource::<OverlayLayerMirror>().0.is_empty());
        assert!(app.world().resource::<PeerLabelEntities>().0.is_empty());
        assert_eq!(app.world().resource::<HoveredTile>().0, None);
        assert!(app.world().resource::<PendingCommands>().is_empty());
        assert!(app.world().resource::<HudToast>().message.is_none());
        assert_eq!(
            app.world().resource::<NetSessionState>().mode,
            SessionMode::Solo
        );
        assert!(!app.world().resource::<NetSessionState>().has_snapshot);
    }

    #[test]
    fn repeated_state_cycling_leaves_zero_leaked_entities_or_duplicate_resources() {
        let profile = test_profile();
        let mut app = build_headless_client_app(profile.clone());

        // Warm up time clock and verify initial MainMenu state.
        app.update();
        let cam_entities: Vec<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<MainCamera>>()
            .iter(app.world())
            .collect();
        assert_eq!(cam_entities.len(), 1);
        let cam_entity = cam_entities[0];
        let baseline_persistent = persistent_baseline_entities(&mut app);
        let home_menu_entity_count = non_resource_entities(&mut app)
            .into_iter()
            .filter(|e| !baseline_persistent.contains(e))
            .count();
        assert!(home_menu_entity_count > 0);
        assert_clean_main_menu(
            &mut app,
            cam_entity,
            &baseline_persistent,
            home_menu_entity_count,
        );

        // 1. MainMenu -> Solo (InGame)
        *app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::solo_profile(profile.clone());
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::InGame);
        app.update();

        assert_eq!(
            app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        assert_eq!(
            app.world().resource::<State<PlayState>>().get(),
            &PlayState::Running
        );
        assert!(app.world().get_resource::<State<MenuScreen>>().is_none());
        assert!(
            app.world()
                .get_resource::<AuthoritativeSimWorld>()
                .is_none()
        );
        assert_eq!(count_with::<TerrainLayer>(&mut app), 1);
        assert_eq!(count_with::<BuildingLayer>(&mut app), 1);
        assert_eq!(count_with::<OverlayLayer>(&mut app), 1);
        assert_eq!(count_with::<TopBarRoot>(&mut app), 1);
        assert_eq!(count_with::<ToastRoot>(&mut app), 1);
        assert_eq!(count_with::<StatusBarRoot>(&mut app), 1);
        assert_eq!(count_with::<TilePos>(&mut app), 16 * 16);

        // Place a building and verify solo simulation advances.
        let build_pos = app
            .world()
            .resource::<LocalSimWorld>()
            .world()
            .terrain()
            .iter()
            .find(|(_, terrain)| terrain.is_buildable())
            .map(|(pos, _)| pos)
            .expect("buildable tile exists");
        app.world_mut().resource_mut::<PendingCommands>().push(
            PlayerCommand::PlaceBuilding {
                pos: build_pos,
                kind: BuildingKind::Conduit,
            },
            false,
        );
        app.update();
        assert!(
            app.world()
                .resource::<LocalSimWorld>()
                .world()
                .building_at(build_pos)
                .is_some()
        );
        assert_eq!(app.world().resource::<BuildingLayerMirror>().0.len(), 1);

        // Pausing Solo stops sim tick progression and spawns PauseMenuRoot.
        app.world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        app.update();
        assert_eq!(count_with::<PauseMenuRoot>(&mut app), 1);
        let paused_tick = app.world().resource::<LocalSimWorld>().world().tick();
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<LocalSimWorld>().world().tick(),
            paused_tick
        );

        // 2. Solo -> MainMenu
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::MainMenu);
        app.update();
        assert_clean_main_menu(
            &mut app,
            cam_entity,
            &baseline_persistent,
            home_menu_entity_count,
        );
        let menu_active_resources = active_resource_names(&mut app);

        // 3. MainMenu -> Host (InGame)
        let host_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        *app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::host_profile(profile.clone(), host_addr, "HostP1");
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::InGame);

        for _ in 0..20 {
            app.update();
            if app.world().resource::<NetSessionState>().has_snapshot {
                break;
            }
        }
        assert!(
            app.world().resource::<NetSessionState>().has_snapshot,
            "HostClient must connect and receive WorldSnapshot"
        );
        assert_eq!(
            app.world().resource::<NetSessionState>().local_player_id,
            Some(PlayerId(1))
        );
        assert!(
            app.world()
                .get_resource::<AuthoritativeSimWorld>()
                .is_some()
        );
        assert_eq!(count_with::<Server>(&mut app), 1);
        assert_eq!(count_with::<Client>(&mut app), 1);

        let bound_host_addr = app
            .world_mut()
            .query_filtered::<&LocalAddr, With<Server>>()
            .single(app.world())
            .expect("host server has bound LocalAddr")
            .0;
        assert_ne!(bound_host_addr.port(), 0);

        // Pausing in Host mode blocks local input ONLY while server & lockstep keep ticking.
        app.world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        app.update();
        let host_tick_before = app
            .world()
            .resource::<AuthoritativeSimWorld>()
            .world()
            .tick();
        app.update();
        app.update();
        app.update();
        assert!(
            app.world()
                .resource::<AuthoritativeSimWorld>()
                .world()
                .tick()
                > host_tick_before,
            "multiplayer simulation must keep ticking while PlayState::Paused"
        );

        // 4. Host -> MainMenu
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::MainMenu);
        app.update();
        assert_clean_main_menu(
            &mut app,
            cam_entity,
            &baseline_persistent,
            home_menu_entity_count,
        );
        assert_eq!(active_resource_names(&mut app), menu_active_resources);
        let post_host_total_entities = app.world().entities().count_spawned();

        // Verify UDP socket was unbound immediately (same port can be rebound right away)
        // and re-hosting on the exact same port succeeds without AddrInUse.
        let rebound = std::net::UdpSocket::bind(bound_host_addr);
        assert!(
            rebound.is_ok(),
            "host UDP port {bound_host_addr} must be released immediately on MainMenu return"
        );
        drop(rebound);

        // 4b. Second MainMenu -> Host -> MainMenu on the exact same port + verify zero slot growth.
        *app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::host_profile(profile.clone(), bound_host_addr, "HostP1");
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::InGame);
        for _ in 0..20 {
            app.update();
            if app.world().resource::<NetSessionState>().has_snapshot {
                break;
            }
        }
        assert!(app.world().resource::<NetSessionState>().has_snapshot);
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::MainMenu);
        app.update();
        assert_clean_main_menu(
            &mut app,
            cam_entity,
            &baseline_persistent,
            home_menu_entity_count,
        );
        assert_eq!(active_resource_names(&mut app), menu_active_resources);
        assert_eq!(
            app.world().entities().count_spawned(),
            post_host_total_entities
        );

        // 5. MainMenu -> Solo -> MainMenu (second clean pass)
        *app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::solo_profile(profile);
        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::InGame);
        app.update();

        assert!(
            app.world()
                .resource::<LocalSimWorld>()
                .world()
                .buildings()
                .is_empty(),
            "fresh Solo run must not inherit buildings from prior session"
        );
        assert!(
            app.world()
                .get_resource::<AuthoritativeSimWorld>()
                .is_none()
        );
        assert_eq!(count_with::<TilePos>(&mut app), 16 * 16);

        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::MainMenu);
        app.update();
        assert_clean_main_menu(
            &mut app,
            cam_entity,
            &baseline_persistent,
            home_menu_entity_count,
        );
        assert_eq!(active_resource_names(&mut app), menu_active_resources);
        assert_eq!(
            app.world().entities().count_spawned(),
            post_host_total_entities
        );

        // 6. MainMenu sub-screen cycle: Home -> LoadGame -> Settings -> Home.
        app.world_mut()
            .resource_mut::<NextState<MenuScreen>>()
            .set_if_different(MenuScreen::LoadGame);
        app.update();
        assert_eq!(count_with::<LoadGameMenuRoot>(&mut app), 1);
        assert_eq!(count_with::<MainMenuRoot>(&mut app), 0);

        app.world_mut()
            .resource_mut::<NextState<MenuScreen>>()
            .set_if_different(MenuScreen::Settings);
        app.update();
        assert_eq!(count_with::<SettingsMenuRoot>(&mut app), 1);
        assert_eq!(count_with::<LoadGameMenuRoot>(&mut app), 0);

        app.world_mut()
            .resource_mut::<NextState<MenuScreen>>()
            .set_if_different(MenuScreen::Home);
        app.update();
        assert_clean_main_menu(
            &mut app,
            cam_entity,
            &baseline_persistent,
            home_menu_entity_count,
        );
        // First MenuScreen transition lazily inserts Bevy's `PreviousState<MenuScreen>`.
        let mut expected_after_menu_nav = menu_active_resources;
        expected_after_menu_nav.push(
            "bevy_state::state::resources::PreviousState<client_bevy::state::MenuScreen>"
                .to_owned(),
        );
        expected_after_menu_nav.sort();
        assert_eq!(active_resource_names(&mut app), expected_after_menu_nav);
        assert_eq!(
            app.world().entities().count_spawned(),
            post_host_total_entities
        );
    }

    #[test]
    fn connecting_join_transitions_to_ingame_and_cleans_up_on_exit() {
        let profile = test_profile();

        // 1. Bring up a Host app on an OS-assigned localhost port.
        let mut host_app = build_headless_client_app(profile.clone());
        host_app.update();
        let host_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        *host_app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::host_profile(profile.clone(), host_addr, "HostP1");
        host_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::InGame);
        for _ in 0..20 {
            host_app.update();
            if host_app.world().resource::<NetSessionState>().has_snapshot {
                break;
            }
        }
        assert!(host_app.world().resource::<NetSessionState>().has_snapshot);
        let bound_host_addr = host_app
            .world_mut()
            .query_filtered::<&LocalAddr, With<Server>>()
            .single(host_app.world())
            .expect("host server bound addr")
            .0;

        // 2. Join client starts in MainMenu -> Connecting -> auto-enters InGame on WorldSnapshot.
        let mut join_app = build_headless_client_app(profile.clone());
        join_app.update();
        let join_cam = join_app
            .world_mut()
            .query_filtered::<Entity, With<MainCamera>>()
            .single(join_app.world())
            .expect("join MainCamera");
        let join_baseline = persistent_baseline_entities(&mut join_app);
        let join_home_count = non_resource_entities(&mut join_app)
            .into_iter()
            .filter(|e| !join_baseline.contains(e))
            .count();

        *join_app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::join(profile.clone(), bound_host_addr, "JoinP2", 777);
        join_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::Connecting);
        join_app.update();
        assert_eq!(
            join_app.world().resource::<State<AppState>>().get(),
            &AppState::Connecting
        );
        assert_eq!(count_with::<Client>(&mut join_app), 1);

        for _ in 0..40 {
            host_app.update();
            join_app.update();
            if join_app.world().resource::<State<AppState>>().get() == &AppState::InGame {
                break;
            }
        }
        assert_eq!(
            join_app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        assert!(join_app.world().resource::<NetSessionState>().has_snapshot);
        assert_eq!(
            join_app
                .world()
                .resource::<NetSessionState>()
                .local_player_id,
            Some(PlayerId(2))
        );
        assert_eq!(count_with::<Client>(&mut join_app), 1);
        assert_eq!(count_with::<TerrainLayer>(&mut join_app), 1);
        assert_eq!(count_with::<TopBarRoot>(&mut join_app), 1);
        assert_eq!(count_with::<TilePos>(&mut join_app), 16 * 16);

        // 3. Exiting Join InGame -> MainMenu cleanly disconnects & despawns everything.
        join_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::MainMenu);
        join_app.update();
        assert_clean_main_menu(&mut join_app, join_cam, &join_baseline, join_home_count);

        // 4. Canceling from Connecting -> MainMenu also tears down RemoteUdpClient cleanly.
        *join_app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::join(profile, bound_host_addr, "JoinP2", 778);
        join_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::Connecting);
        join_app.update();
        assert_eq!(count_with::<Client>(&mut join_app), 1);

        join_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::MainMenu);
        join_app.update();
        assert_clean_main_menu(&mut join_app, join_cam, &join_baseline, join_home_count);
    }

    #[test]
    fn pause_return_to_menu_releases_host_port_with_connected_peer_and_rehosts_same_port() {
        let profile = test_profile();

        // Pick a free ephemeral UDP port and release it before hosting.
        let probe = std::net::UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .expect("probe ephemeral port");
        let fixed_host_addr = probe.local_addr().expect("probe addr");
        drop(probe);

        let mut host_app = build_headless_client_app(profile.clone());
        host_app.update();
        let host_cam = host_app
            .world_mut()
            .query_filtered::<Entity, With<MainCamera>>()
            .single(host_app.world())
            .expect("host MainCamera");
        let host_baseline = persistent_baseline_entities(&mut host_app);
        let host_home_count = non_resource_entities(&mut host_app)
            .into_iter()
            .filter(|e| !host_baseline.contains(e))
            .count();

        *host_app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::host_profile(profile.clone(), fixed_host_addr, "HostP1");
        host_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::InGame);
        for _ in 0..20 {
            host_app.update();
            if host_app.world().resource::<NetSessionState>().has_snapshot {
                break;
            }
        }
        assert!(host_app.world().resource::<NetSessionState>().has_snapshot);

        // Connect a remote UDP peer to the active host.
        let mut join_app = build_headless_client_app(profile.clone());
        join_app.update();
        *join_app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::join(profile.clone(), fixed_host_addr, "JoinP2", 808);
        join_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::Connecting);
        for _ in 0..40 {
            host_app.update();
            join_app.update();
            if join_app.world().resource::<State<AppState>>().get() == &AppState::InGame
                && host_app.world().resource::<ConnectedPeerRegistry>().len() == 2
            {
                break;
            }
        }
        assert_eq!(
            join_app.world().resource::<State<AppState>>().get(),
            &AppState::InGame
        );
        assert_eq!(
            host_app.world().resource::<ConnectedPeerRegistry>().len(),
            2
        );

        // Open Pause Menu on Host and trigger ReturnToMainMenu.
        host_app
            .world_mut()
            .resource_mut::<NextState<PlayState>>()
            .set_if_different(PlayState::Paused);
        host_app.update();
        assert_eq!(count_with::<PauseMenuRoot>(&mut host_app), 1);

        host_app
            .world_mut()
            .write_message(crate::ui::MenuAction::ReturnToMainMenu);
        host_app.update();
        host_app.update();
        assert_clean_main_menu(&mut host_app, host_cam, &host_baseline, host_home_count);

        // Immediately verify UDP port was released and re-hosting on exact same port succeeds.
        let rebound = std::net::UdpSocket::bind(fixed_host_addr);
        assert!(
            rebound.is_ok(),
            "host port {fixed_host_addr} must be freed immediately after Pause Return to Menu"
        );
        drop(rebound);

        *host_app.world_mut().resource_mut::<ActiveSessionConfig>() =
            ActiveSessionConfig::host_profile(profile, fixed_host_addr, "HostP1");
        host_app
            .world_mut()
            .resource_mut::<NextState<AppState>>()
            .set_if_different(AppState::InGame);
        for _ in 0..20 {
            host_app.update();
            if host_app.world().resource::<NetSessionState>().has_snapshot {
                break;
            }
        }
        assert!(host_app.world().resource::<NetSessionState>().has_snapshot);
        assert_eq!(count_with::<Server>(&mut host_app), 1);
    }
}
