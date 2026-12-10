// SPDX-License-Identifier: MPL-2.0
//! Top-level client application state machine, sub-states, and session launch configuration.

use std::net::SocketAddr;

use bevy::prelude::*;
use bevy::state::app::AppExtStates;
use sim_core::{PlanetProfile, SimWorld};

use crate::net::SessionMode;

/// Top-level lifecycle state for `client_bevy`.
#[derive(States, Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect)]
pub enum AppState {
    #[default]
    MainMenu,
    Connecting,
    InGame,
}

/// Active screen within [`AppState::MainMenu`].
#[derive(SubStates, Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect)]
#[source(AppState = AppState::MainMenu)]
#[allow(dead_code)] // Sub-screens are wired progressively by Phase 3 menu UI stories.
pub enum MenuScreen {
    #[default]
    Home,
    NewGame,
    LoadGame,
    Multiplayer,
    Mods,
    Settings,
    About,
}

/// Simulation pause sub-state scoped strictly to [`AppState::InGame`].
#[derive(SubStates, Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect)]
#[source(AppState = AppState::InGame)]
#[allow(dead_code)] // Paused state is toggled by Phase 3 ESC pause overlay and tested headless.
pub enum PlayState {
    #[default]
    Running,
    Paused,
}

/// Ordered system sets within [`OnEnter(AppState::InGame)`] ensuring session state
/// (`LocalSimWorld`, `NetSessionState`, `AuthoritativeSimWorld`) is hydrated before
/// the camera, tilemaps, and HUD are spawned or reset.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InGameEnterSet {
    PrepareSession,
    SpawnView,
}

/// Source used to initialize `SimWorld` when entering a Solo or Host session.
#[derive(Clone, Debug)]
#[allow(dead_code)] // PreloadedWorld will also be populated by Phase 3 LoadGame `.cpsave` UI.
pub enum SessionWorldSource {
    PlanetProfile(PlanetProfile),
    PreloadedWorld(Box<SimWorld>),
}

impl SessionWorldSource {
    /// Instantiate a fresh [`SimWorld`] from the configured profile or preloaded snapshot.
    pub fn build_world(&self) -> SimWorld {
        match self {
            Self::PlanetProfile(profile) => SimWorld::new(profile.clone()),
            Self::PreloadedWorld(world) => (**world).clone(),
        }
    }
}

/// Configuration describing the pending or active game session across state transitions.
#[derive(Resource, Clone, Debug)]
#[allow(dead_code)] // `default_profile` is retained for Phase 3 NewGame/Host menu resets.
pub struct ActiveSessionConfig {
    pub mode: SessionMode,
    pub default_profile: PlanetProfile,
    pub world_source: SessionWorldSource,
}

impl ActiveSessionConfig {
    /// Build a Solo session configuration backed by a [`PlanetProfile`].
    pub fn solo_profile(profile: PlanetProfile) -> Self {
        Self {
            mode: SessionMode::Solo,
            default_profile: profile.clone(),
            world_source: SessionWorldSource::PlanetProfile(profile),
        }
    }

    /// Build a Host-client co-op session configuration backed by a [`PlanetProfile`].
    pub fn host_profile(
        profile: PlanetProfile,
        bind_addr: SocketAddr,
        name: impl Into<String>,
    ) -> Self {
        Self {
            mode: SessionMode::Host {
                bind_addr,
                name: name.into(),
            },
            default_profile: profile.clone(),
            world_source: SessionWorldSource::PlanetProfile(profile),
        }
    }

    /// Build a Join-client configuration targeting a remote server address.
    pub fn join(
        default_profile: PlanetProfile,
        server_addr: SocketAddr,
        name: impl Into<String>,
        client_id: u64,
    ) -> Self {
        Self {
            mode: SessionMode::Join {
                server_addr,
                name: name.into(),
                client_id,
            },
            default_profile: default_profile.clone(),
            world_source: SessionWorldSource::PlanetProfile(default_profile),
        }
    }
}

/// Registers [`AppState`], [`MenuScreen`], [`PlayState`], and [`InGameEnterSet`] ordering.
pub struct StatePlugin {
    pub initial_state: AppState,
}

impl Plugin for StatePlugin {
    fn build(&self, app: &mut App) {
        app.insert_state(self.initial_state)
            .add_sub_state::<MenuScreen>()
            .add_sub_state::<PlayState>()
            .register_type_mutable_state::<AppState>()
            .register_type_mutable_state::<MenuScreen>()
            .register_type_mutable_state::<PlayState>()
            .configure_sets(
                OnEnter(AppState::InGame),
                (InGameEnterSet::PrepareSession, InGameEnterSet::SpawnView).chain(),
            )
            .add_systems(
                OnEnter(AppState::InGame),
                ApplyDeferred
                    .after(InGameEnterSet::PrepareSession)
                    .before(InGameEnterSet::SpawnView),
            );
    }
}
