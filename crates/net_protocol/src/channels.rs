// SPDX-License-Identifier: MPL-2.0
//! Lightyear transport channel definitions for Chokeprice.

use core::time::Duration;

use bevy::prelude::*;
use lightyear::prelude::*;

/// Maximum broadcast frequency for unreliable peer cursor updates (15 Hz).
pub const CURSOR_MAX_RATE_HZ: u64 = 15;

/// Minimum interval between cursor packets on [`CursorUnreliableChannel`].
pub const CURSOR_SEND_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / CURSOR_MAX_RATE_HZ);

/// Reliable ordered channel carrying snapshots, player commands, accepted batches,
/// rejection notifications, peer rosters, and periodic state checksums.
pub struct ReliableOrderedChannel;

/// Sequenced unreliable channel carrying throttled 15 Hz peer cursor presence updates.
pub struct CursorUnreliableChannel;

pub(crate) fn register_channels(app: &mut App) {
    app.add_channel::<ReliableOrderedChannel>(ChannelSettings {
        mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
        ..ChannelSettings::default()
    })
    .add_direction(NetworkDirection::Bidirectional);

    app.add_channel::<CursorUnreliableChannel>(ChannelSettings {
        mode: ChannelMode::SequencedUnreliable,
        send_frequency: CURSOR_SEND_INTERVAL,
        retry_unsent_messages: false,
        ..ChannelSettings::default()
    })
    .add_direction(NetworkDirection::Bidirectional);
}
