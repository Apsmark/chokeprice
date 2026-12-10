// SPDX-License-Identifier: MPL-2.0
//! Authoritative local `SimWorld` resource, 10 Hz fixed simulation loop, and command queue.

use std::collections::VecDeque;

use bevy::prelude::*;
use sim_core::{CommandError, PlayerCommand, PlayerId, SimWorld, TICKS_PER_SECOND};

/// Relative path under `assets/` for the Session 3 prototype planet profile.
pub const PLANET_PROFILE_ASSET_PATH: &str = "planets/mars_prototype.ron";

/// Local player identifier for single-client Session 3 command submission.
pub const LOCAL_PLAYER_ID: PlayerId = PlayerId(1);

/// Duration in seconds that an error toast remains visible on the HUD.
const TOAST_DURATION_SECS: f32 = 2.5;

/// Read-only-exposed wrapper around the authoritative `SimWorld`.
///
/// Keeping `world` private to this module guarantees that rendering, camera,
/// input, and HUD systems can only inspect state through `.world()` while all
/// mutations flow exclusively through `SimWorld::apply_command` and `SimWorld::step`
/// inside `run_sim_tick`.
#[derive(Resource)]
pub struct LocalSimWorld {
    world: SimWorld,
}

impl LocalSimWorld {
    pub fn new(world: SimWorld) -> Self {
        Self { world }
    }

    /// Read-only view of the authoritative simulation world.
    pub fn world(&self) -> &SimWorld {
        &self.world
    }
}

/// Pending player command awaiting submission on the next 10 Hz simulation tick.
#[derive(Clone, Copy, Debug)]
pub struct QueuedCommand {
    pub cmd: PlayerCommand,
    pub suppress_occupied_toast: bool,
}

/// FIFO queue bridging frame-rate `Update` input to 10 Hz `FixedUpdate` execution.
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
}

/// Ephemeral error toast state displayed beneath the top-bar HUD.
#[derive(Resource, Default, Debug)]
pub struct HudToast {
    pub message: Option<String>,
    pub remaining_secs: f32,
}

impl HudToast {
    pub fn show(&mut self, message: impl Into<String>) {
        self.message = Some(message.into());
        self.remaining_secs = TOAST_DURATION_SECS;
    }
}

/// Plugin driving `LocalSimWorld` at 10 Hz in `FixedUpdate`.
pub struct SimPlugin;

impl Plugin for SimPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Time::<Fixed>::from_hz(f64::from(TICKS_PER_SECOND)))
            .init_resource::<PendingCommands>()
            .init_resource::<HudToast>()
            .add_systems(FixedUpdate, run_sim_tick)
            .add_systems(Update, tick_toast_timer);
    }
}

fn run_sim_tick(
    mut sim: ResMut<LocalSimWorld>,
    mut pending: ResMut<PendingCommands>,
    mut toast: ResMut<HudToast>,
) {
    while let Some(queued) = pending.queue.pop_front() {
        let tick = sim.world.tick();
        match sim.world.apply_command(tick, LOCAL_PLAYER_ID, queued.cmd) {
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
