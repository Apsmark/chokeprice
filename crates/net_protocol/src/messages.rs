// SPDX-License-Identifier: MPL-2.0
//! Authoritative lockstep wire messages shared across `server_headless` and `client_bevy`.

use core::fmt;

use bevy::prelude::*;
use lightyear::prelude::*;
use serde::{Deserialize, Serialize};
use sim_core::{CommandError, PlayerCommand, PlayerId, SimWorld, SnapshotError, Tick, TilePos};

/// Client -> Server greeting announcing the player's display name and active mod-set hash on connect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientHello {
    pub name: String,
    pub mod_set_hash: [u8; 32],
}

/// Targeted Server -> Client handshake rejection sent on [`crate::ReliableOrderedChannel`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinRejected {
    pub reason: String,
}

/// Client -> Server construction or demolition request sent on [`crate::ReliableOrderedChannel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCommandRequest {
    pub client_seq: u32,
    pub command: PlayerCommand,
    pub suppress_occupied_toast: bool,
}

/// Client -> Server hovered tile presence sent at most 15 Hz on [`crate::CursorUnreliableChannel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCursorUpdate {
    pub tile: Option<TilePos>,
}

/// Server -> Client full `postcard`-encoded `SimWorld` snapshot sent on join/late-join.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub assigned_player_id: PlayerId,
    pub tick: Tick,
    pub world_postcard: Vec<u8>,
    pub state_hash: [u8; 32],
}

/// Errors produced when restoring and validating a [`WorldSnapshot`].
#[derive(Debug)]
pub enum SnapshotRestoreError {
    Decode(SnapshotError),
    HashMismatch {
        expected: [u8; 32],
        actual: [u8; 32],
    },
}

impl fmt::Display for SnapshotRestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(err) => write!(f, "failed to decode world snapshot: {err}"),
            Self::HashMismatch { .. } => {
                write!(f, "restored snapshot state_hash did not match host digest")
            }
        }
    }
}

impl std::error::Error for SnapshotRestoreError {}

impl WorldSnapshot {
    /// Capture an exact canonical snapshot of `world` for `assigned_player_id`.
    pub fn from_world(
        assigned_player_id: PlayerId,
        world: &SimWorld,
    ) -> Result<Self, postcard::Error> {
        Ok(Self {
            assigned_player_id,
            tick: world.tick(),
            world_postcard: world.canonical_bytes()?,
            state_hash: world.state_hash(),
        })
    }

    /// Reconstruct `SimWorld` and verify its `blake3` digest matches the host header.
    pub fn restore_world(&self) -> Result<SimWorld, SnapshotRestoreError> {
        let world = SimWorld::from_canonical_bytes(&self.world_postcard)
            .map_err(SnapshotRestoreError::Decode)?;
        let actual = world.state_hash();
        if actual != self.state_hash {
            return Err(SnapshotRestoreError::HashMismatch {
                expected: self.state_hash,
                actual,
            });
        }
        Ok(world)
    }
}

/// Single host-accepted command stamped with the winning `PlayerId`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptedCommand {
    pub player_id: PlayerId,
    pub command: PlayerCommand,
}

/// Server -> Client authoritative tick batch emitted once per 10 Hz tick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptedCommandBatch {
    pub tick: Tick,
    pub commands: Vec<AcceptedCommand>,
}

/// Deterministic `blake3` digest over a non-empty command batch for JSONL desync diagnosis.
pub fn command_batch_hash(tick: Tick, commands: &[AcceptedCommand]) -> Option<[u8; 32]> {
    if commands.is_empty() {
        return None;
    }
    let bytes = postcard::to_allocvec(&(tick, commands)).ok()?;
    Some(*blake3::hash(&bytes).as_bytes())
}

/// Targeted Server -> Client rejection toast when a submitted command loses validation or race.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRejected {
    pub tick: Tick,
    pub error: CommandError,
    pub suppress_occupied_toast: bool,
}

/// Server -> Client periodic `SimWorld::state_hash()` report for lockstep verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksumReport {
    pub tick: Tick,
    pub state_hash: [u8; 32],
}

/// Metadata describing one connected co-op peer in deterministic `PlayerId` order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerDescriptor {
    pub player_id: PlayerId,
    pub name: String,
    pub color_rgb: [u8; 3],
}

/// Server -> Client authoritative roster of currently connected peers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerRoster {
    pub peers: Vec<PeerDescriptor>,
}

/// Remote hovered tile update for a single peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerCursor {
    pub player_id: PlayerId,
    pub tile: Option<TilePos>,
}

/// Server -> Client coalesced peer cursor batch delivered over [`crate::CursorUnreliableChannel`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerCursorBatch {
    pub cursors: Vec<PeerCursor>,
}

pub(crate) fn register_messages(app: &mut App) {
    // Client -> Server messages
    app.register_message::<ClientHello>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<ClientCommandRequest>()
        .add_direction(NetworkDirection::ClientToServer);
    app.register_message::<ClientCursorUpdate>()
        .add_direction(NetworkDirection::ClientToServer);

    // Server -> Client messages (WorldSnapshot registered first so join payload precedes tick batches).
    app.register_message::<WorldSnapshot>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<JoinRejected>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<PeerRoster>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<AcceptedCommandBatch>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<CommandRejected>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<ChecksumReport>()
        .add_direction(NetworkDirection::ServerToClient);
    app.register_message::<PeerCursorBatch>()
        .add_direction(NetworkDirection::ServerToClient);
}
