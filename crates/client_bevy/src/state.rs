// SPDX-License-Identifier: MPL-2.0
//! Top-level client application state machine, sub-states, and session launch configuration.

use std::net::SocketAddr;

use bevy::prelude::*;
use bevy::state::app::AppExtStates;
use serde::{Deserialize, Serialize};
use sim_core::{PlanetProfile, SimWorld, vanilla_mod_set_hash};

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
#[derive(
    SubStates, Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize,
)]
#[source(AppState = AppState::MainMenu)]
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
pub struct ActiveSessionConfig {
    pub mode: SessionMode,
    pub default_profile: PlanetProfile,
    pub world_source: SessionWorldSource,
    pub required_mod_set_hash: [u8; 32],
}

impl ActiveSessionConfig {
    /// Build a Solo session configuration backed by a [`PlanetProfile`].
    pub fn solo_profile(profile: PlanetProfile) -> Self {
        Self {
            mode: SessionMode::Solo,
            default_profile: profile.clone(),
            world_source: SessionWorldSource::PlanetProfile(profile),
            required_mod_set_hash: vanilla_mod_set_hash(),
        }
    }

    /// Build a Solo session configuration backed by a preloaded [`SimWorld`] snapshot.
    pub fn solo_world(default_profile: PlanetProfile, world: SimWorld) -> Self {
        Self {
            mode: SessionMode::Solo,
            default_profile,
            world_source: SessionWorldSource::PreloadedWorld(Box::new(world)),
            required_mod_set_hash: vanilla_mod_set_hash(),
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
            required_mod_set_hash: vanilla_mod_set_hash(),
        }
    }

    /// Build a Host-client co-op session configuration backed by a preloaded [`SimWorld`] snapshot.
    pub fn host_world(
        default_profile: PlanetProfile,
        world: SimWorld,
        bind_addr: SocketAddr,
        name: impl Into<String>,
        required_mod_set_hash: [u8; 32],
    ) -> Self {
        Self {
            mode: SessionMode::Host {
                bind_addr,
                name: name.into(),
            },
            default_profile,
            world_source: SessionWorldSource::PreloadedWorld(Box::new(world)),
            required_mod_set_hash,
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
            required_mod_set_hash: vanilla_mod_set_hash(),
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
