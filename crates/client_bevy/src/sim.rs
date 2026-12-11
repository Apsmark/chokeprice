// SPDX-License-Identifier: MPL-2.0
//! Read-only-exposed `SimWorld` mirror, solo 10 Hz tick driver, and HUD toast queue.

use std::collections::VecDeque;

use bevy::prelude::*;
use sim_core::{CommandError, PlayerCommand, PlayerId, SimWorld, TICKS_PER_SECOND, Tick};

use crate::net::SessionMode;
use crate::save_io::WorldReloaded;
use crate::state::{AppState, PlayState};

/// Relative path under `assets/` for the prototype planet profile.
pub const PLANET_PROFILE_ASSET_PATH: &str = "planets/mars_prototype.ron";

/// Local player identifier for `--solo` mode.
pub const SOLO_PLAYER_ID: PlayerId = PlayerId(1);

/// Duration in seconds that an error toast remains visible on the HUD.
const TOAST_DURATION_SECS: f32 = 2.5;

/// Read-only-exposed wrapper around the client's local mirror of `SimWorld`.
///
/// Keeping `world` private to `crate::sim` and exposing controlled `pub(crate)`
/// helpers exclusively for `crate::net` ensures rendering, camera, input, and HUD
/// systems only ever inspect state through `.world()` and never mutate simulation
/// truth directly outside command execution.
#[derive(Resource)]
pub struct LocalSimWorld {
    world: SimWorld,
    snapshot_epoch: u64,
}

impl LocalSimWorld {
    pub fn new(world: SimWorld) -> Self {
        Self {
            world,
            snapshot_epoch: 0,
        }
    }

    /// Read-only view of the mirrored simulation world.
    pub fn world(&self) -> &SimWorld {
        &self.world
    }

    /// Monotonic counter incremented whenever a full `WorldSnapshot` replaces `world`.
    pub const fn snapshot_epoch(&self) -> u64 {
        self.snapshot_epoch
    }

    pub(crate) fn replace_world(&mut self, world: SimWorld) {
        self.world = world;
        self.snapshot_epoch = self.snapshot_epoch.saturating_add(1);
    }

    pub(crate) fn apply_replicated_command(
        &mut self,
        tick: Tick,
        player_id: PlayerId,
        cmd: PlayerCommand,
    ) -> Result<(), CommandError> {
        self.world.apply_command(tick, player_id, cmd).map(|_| ())
    }

    pub(crate) fn step_replicated(&mut self) {
        self.world.step();
    }
}

/// Pending player command awaiting solo execution or network submission to the Host.
#[derive(Clone, Copy, Debug)]
pub struct QueuedCommand {
    pub cmd: PlayerCommand,
    pub suppress_occupied_toast: bool,
}

/// FIFO queue bridging frame-rate `Update` input to solo `FixedUpdate` or Lightyear outbound send.
#[derive(Resource, Default)]
pub struct PendingCommands {
    queue: VecDeque<QueuedCommand>,
}

impl PendingCommands {
    pub fn push(&mut self, cmd: PlayerCommand, suppress_occupied_toast: bool) {
        self.queue.push_back(QueuedCommand {
            cmd,
            suppress_occupied_toast,
        });
    }

    pub(crate) fn pop_front(&mut self) -> Option<QueuedCommand> {
        self.queue.pop_front()
    }

    pub fn clear(&mut self) {
        self.queue.clear();
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

/// Visual severity for [`HudToast`] banners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastKind {
    #[default]
    Error,
    Warning,
    Info,
}

/// Ephemeral toast state displayed beneath the top-bar HUD and on menu toast banners.
#[derive(Resource, Default, Debug)]
pub struct HudToast {
    pub message: Option<String>,
    pub kind: ToastKind,
    pub remaining_secs: f32,
}

impl HudToast {
    /// Display an error toast (alias for [`Self::error`]).
    pub fn show(&mut self, message: impl Into<String>) {
        self.error(message);
    }

    /// Display an error toast for [`TOAST_DURATION_SECS`].
    pub fn error(&mut self, message: impl Into<String>) {
        self.message = Some(message.into());
        self.kind = ToastKind::Error;
        self.remaining_secs = TOAST_DURATION_SECS;
    }

    /// Display a non-blocking warning toast for double the standard duration.
    pub fn warn(&mut self, message: impl Into<String>) {
        self.message = Some(message.into());
        self.kind = ToastKind::Warning;
        self.remaining_secs = TOAST_DURATION_SECS * 2.0;
    }

    /// Display an informational toast for [`TOAST_DURATION_SECS`].
    pub fn info(&mut self, message: impl Into<String>) {
        self.message = Some(message.into());
        self.kind = ToastKind::Info;
        self.remaining_secs = TOAST_DURATION_SECS;
    }
}

/// Plugin driving solo simulation ticks at 10 Hz (`FixedUpdate`) and toast lifetimes.
pub struct SimPlugin;

impl Plugin for SimPlugin {
    fn build(&self, app: &mut App) {
        if app.world().get_resource::<Time<Fixed>>().is_none() {
            app.insert_resource(Time::<Fixed>::from_hz(f64::from(TICKS_PER_SECOND)));
        } else {
            app.world_mut()
                .resource_mut::<Time<Fixed>>()
                .set_timestep_hz(f64::from(TICKS_PER_SECOND));
        }

        app.init_resource::<PendingCommands>()
            .init_resource::<HudToast>()
            .add_systems(
                FixedUpdate,
                run_solo_sim_tick.run_if(
                    is_solo_mode
                        .and_then(in_state(AppState::InGame))
                        .and_then(in_state(PlayState::Running)),
                ),
            )
            .add_systems(Update, tick_toast_timer)
            .add_systems(
                Update,
                clear_pending_on_reload.run_if(on_message::<WorldReloaded>),
            )
            .add_systems(OnExit(AppState::InGame), cleanup_sim_on_exit);
    }
}

fn clear_pending_on_reload(mut pending: ResMut<PendingCommands>) {
    pending.clear();
}

fn cleanup_sim_on_exit(mut pending: ResMut<PendingCommands>, mut toast: ResMut<HudToast>) {
    pending.clear();
    *toast = HudToast::default();
}

pub(crate) fn is_solo_mode(session: Option<Res<crate::net::NetSessionState>>) -> bool {
    session.is_none_or(|state| matches!(state.mode, SessionMode::Solo))
}

fn run_solo_sim_tick(
    mut sim: ResMut<LocalSimWorld>,
    mut pending: ResMut<PendingCommands>,
    mut toast: ResMut<HudToast>,
) {
    while let Some(queued) = pending.pop_front() {
        let tick = sim.world.tick();
        match sim.world.apply_command(tick, SOLO_PLAYER_ID, queued.cmd) {
            Ok(_event) => {}
            Err(CommandError::TileOccupied { .. }) if queued.suppress_occupied_toast => {}
            Err(err) => {
                toast.show(err.to_string());
            }
        }
    }

    sim.world.step();
}

fn tick_toast_timer(time: Res<Time>, mut toast: ResMut<HudToast>) {
    if toast.message.is_none() {
        return;
    }

    toast.remaining_secs -= time.delta_secs();
    if toast.remaining_secs <= 0.0 {
        toast.message = None;
        toast.remaining_secs = 0.0;
    }
}
