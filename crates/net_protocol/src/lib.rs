// SPDX-License-Identifier: MPL-2.0
//! Shared network protocol contracts for Chokeprice.
//!
//! Defines wire commands, Lightyear 0.31 channels, snapshot/checksum payloads,
//! and structured JSONL desync logging shared between `client_bevy` and `server_headless`.

pub mod channels;
pub mod debug_jsonl;
pub mod messages;

use core::time::Duration;

use bevy::prelude::*;
use sim_core::{PlayerId, TICKS_PER_SECOND};

pub use channels::{
    CURSOR_MAX_RATE_HZ, CURSOR_SEND_INTERVAL, CursorUnreliableChannel, ReliableOrderedChannel,
};
pub use debug_jsonl::{
    CHOKEPRICE_DEBUG_JSONL_ENV, DesyncLogEntry, DesyncLogRole, JsonlDesyncLogger, blake3_hex,
};
pub use messages::{
    AcceptedCommand, AcceptedCommandBatch, ChecksumReport, ClientCommandRequest,
    ClientCursorUpdate, ClientHello, CommandRejected, JoinRejected, PeerCursor, PeerCursorBatch,
    PeerDescriptor, PeerRoster, SnapshotRestoreError, WorldSnapshot, command_batch_hash,
};

/// Shared Netcode protocol identifier for Chokeprice Session 4.
pub const PROTOCOL_ID: u64 = 0x4348_4F4B_4550_5231;

/// Shared development Netcode key used by local host/join/headless-server sessions.
pub const DEV_PRIVATE_KEY: [u8; 32] = *b"chokeprice_dev_key_session_4_v01";

/// Default UDP port used by `server_headless` and `client_bevy --host`.
pub const DEFAULT_PORT: u16 = 5000;

/// Authoritative simulation tick cadence for periodic `ChecksumReport` verification.
pub const CHECKSUM_INTERVAL_TICKS: u32 = 50;

/// Maximum UTF-8 scalar length allowed for peer display names.
pub const MAX_PEER_NAME_LEN: usize = 16;

/// Deterministic 8-color Martian/ASCII cursor palette assigned by `PlayerId`.
pub const PEER_COLOR_PALETTE: [[u8; 3]; 8] = [
    [255, 194, 77],  // Amber
    [92, 225, 230],  // Cyan
    [136, 232, 108], // Lime
    [255, 128, 114], // Coral
    [198, 146, 255], // Violet
    [255, 234, 112], // Gold
    [118, 184, 255], // Sky
    [255, 140, 206], // Rose
];

/// Fixed Lightyear tick duration matching `sim_core::TICKS_PER_SECOND` (10 Hz = 100 ms).
pub const fn lightyear_tick_duration() -> Duration {
    Duration::from_nanos(1_000_000_000 / TICKS_PER_SECOND as u64)
}

/// Deterministic palette color assigned to a `PlayerId`.
pub const fn peer_color_for_id(player_id: PlayerId) -> [u8; 3] {
    let idx = (player_id.0.saturating_sub(1) as usize) % PEER_COLOR_PALETTE.len();
    PEER_COLOR_PALETTE[idx]
}

/// Normalize a player display name, clamping length and defaulting blank inputs to `P<id>`.
pub fn sanitize_peer_name(raw: &str, fallback_id: PlayerId) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_PEER_NAME_LEN)
        .collect();
    if cleaned.is_empty() {
        format!("P{}", fallback_id.0)
    } else {
        cleaned
    }
}

/// Shared Lightyear 0.31 protocol plugin registering channels and typed wire messages.
///
/// Must be added after `ServerPlugins` and/or `ClientPlugins` so `MessageRegistry` and
/// `ChannelRegistry` exist before registration and finalize in `Plugin::finish`.
pub struct ProtocolPlugin;

impl Plugin for ProtocolPlugin {
    fn build(&self, app: &mut App) {
        channels::register_channels(app);
        messages::register_messages(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightyear::prelude::*;

    #[test]
    fn sanitize_peer_name_clamps_and_falls_back() {
        assert_eq!(sanitize_peer_name("  P1  ", PlayerId(1)), "P1");
        assert_eq!(sanitize_peer_name("   \n\t ", PlayerId(2)), "P2");
        assert_eq!(
            sanitize_peer_name("VeryLongCompanyOperatorName", PlayerId(3)),
            "VeryLongCompanyO"
        );
    }

    #[test]
    fn protocol_plugin_registers_messages_and_channels() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            lightyear::prelude::server::ServerPlugins {
                tick_duration: lightyear_tick_duration(),
            },
            lightyear::prelude::client::ClientPlugins {
                tick_duration: lightyear_tick_duration(),
            },
            ProtocolPlugin,
        ));
        app.finish();

        assert!(app.is_message_registered::<ClientHello>());
        assert!(app.is_message_registered::<ClientCommandRequest>());
        assert!(app.is_message_registered::<ClientCursorUpdate>());
        assert!(app.is_message_registered::<WorldSnapshot>());
        assert!(app.is_message_registered::<JoinRejected>());
        assert!(app.is_message_registered::<PeerRoster>());
        assert!(app.is_message_registered::<AcceptedCommandBatch>());
        assert!(app.is_message_registered::<CommandRejected>());
        assert!(app.is_message_registered::<ChecksumReport>());
        assert!(app.is_message_registered::<PeerCursorBatch>());
    }

    #[test]
    fn client_hello_and_join_rejected_postcard_round_trip() {
        let hello = ClientHello {
            name: "Operator".to_owned(),
            mod_set_hash: *blake3::hash(b"modset").as_bytes(),
        };
        let hello_bytes = postcard::to_allocvec(&hello).expect("serialize ClientHello");
        let decoded_hello: ClientHello =
            postcard::from_bytes(&hello_bytes).expect("deserialize ClientHello");
        assert_eq!(decoded_hello, hello);

        let rejected = JoinRejected {
            reason: "Mod set mismatch".to_owned(),
        };
        let rejected_bytes = postcard::to_allocvec(&rejected).expect("serialize JoinRejected");
        let decoded_rejected: JoinRejected =
            postcard::from_bytes(&rejected_bytes).expect("deserialize JoinRejected");
        assert_eq!(decoded_rejected, rejected);
    }
}
