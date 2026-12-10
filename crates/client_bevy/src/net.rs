// SPDX-License-Identifier: MPL-2.0
//! Lightyear 0.31 client/host-client wiring, lockstep command replay, and peer cursor presence.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};

use bevy::prelude::*;
use lightyear::prelude::client::*;
use lightyear::prelude::*;
use net_protocol::{
    AcceptedCommand, AcceptedCommandBatch, CURSOR_SEND_INTERVAL, ChecksumReport,
    ClientCommandRequest, ClientCursorUpdate, ClientHello, CommandRejected,
    CursorUnreliableChannel, DEV_PRIVATE_KEY, JoinRejected, JsonlDesyncLogger, PROTOCOL_ID,
    PeerCursorBatch, PeerDescriptor, PeerRoster, ReliableOrderedChannel, WorldSnapshot,
    command_batch_hash,
};
use server_headless::{AuthoritativeServerPlugin, AuthoritativeSimWorld, spawn_netcode_udp_server};
use sim_core::{CommandError, PlayerId, SimWorld, Tick, TilePos, vanilla_mod_set_hash};

use crate::cli::LaunchMode;
use crate::input::InputSystems;
use crate::map::{HoveredTile, update_hovered_tile};
use crate::sim::{HudToast, LocalSimWorld, PendingCommands};

/// Active networking session topology for `client_bevy`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionMode {
    Solo,
    Host {
        bind_addr: SocketAddr,
        name: String,
    },
    Join {
        server_addr: SocketAddr,
        name: String,
        client_id: u64,
    },
}

impl From<&LaunchMode> for SessionMode {
    fn from(mode: &LaunchMode) -> Self {
        match mode {
            LaunchMode::Solo => Self::Solo,
            LaunchMode::Host { bind_addr, name } => Self::Host {
                bind_addr: *bind_addr,
                name: name.clone(),
            },
            LaunchMode::Join {
                server_addr,
                name,
                client_id,
            } => Self::Join {
                server_addr: *server_addr,
                name: name.clone(),
                client_id: *client_id,
            },
        }
    }
}

/// Authoritative lockstep checksum synchronization status shown in the top-right HUD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncStatus {
    Solo,
    Connecting,
    SyncOk {
        last_verified_tick: Tick,
    },
    Desync {
        tick: Tick,
        expected_hash: [u8; 32],
        actual_hash: [u8; 32],
    },
}

/// Client-side multiplayer session state mirrored by HUD and Layer 2 peer cursor systems.
#[derive(Resource, Debug)]
pub struct NetSessionState {
    pub mode: SessionMode,
    pub local_player_id: Option<PlayerId>,
    pub local_name: String,
    pub local_mod_set_hash: [u8; 32],
    pub peers: Vec<PeerDescriptor>,
    pub peer_cursors: BTreeMap<PlayerId, TilePos>,
    pub sync_status: SyncStatus,
    pub has_snapshot: bool,
    pub last_rejected_error: Option<CommandError>,
    pub last_join_rejection: Option<String>,
    next_client_seq: u32,
    pending_batches: BTreeMap<Tick, Vec<AcceptedCommand>>,
    pending_checksums: BTreeMap<Tick, [u8; 32]>,
    last_sent_cursor: Option<Option<TilePos>>,
    cursor_send_timer: Timer,
    hello_sent: bool,
}

impl NetSessionState {
    pub fn from_mode(mode: SessionMode) -> Self {
        let (local_name, sync_status) = match &mode {
            SessionMode::Solo => ("Solo".to_owned(), SyncStatus::Solo),
            SessionMode::Host { name, .. } => (name.clone(), SyncStatus::Connecting),
            SessionMode::Join { name, .. } => (name.clone(), SyncStatus::Connecting),
        };

        Self {
            mode,
            local_player_id: None,
            local_name,
            local_mod_set_hash: vanilla_mod_set_hash(),
            peers: Vec::new(),
            peer_cursors: BTreeMap::new(),
            sync_status,
            has_snapshot: false,
            last_rejected_error: None,
            last_join_rejection: None,
            next_client_seq: 1,
            pending_batches: BTreeMap::new(),
            pending_checksums: BTreeMap::new(),
            last_sent_cursor: None,
            cursor_send_timer: Timer::new(CURSOR_SEND_INTERVAL, TimerMode::Repeating),
            hello_sent: false,
        }
    }

    pub fn is_networked(&self) -> bool {
        !matches!(self.mode, SessionMode::Solo)
    }

    fn allocate_seq(&mut self) -> u32 {
        let seq = self.next_client_seq;
        self.next_client_seq = self.next_client_seq.saturating_add(1);
        seq
    }
}

/// Plugin configuring Lightyear 0.31 client/host-client systems and lockstep replay.
pub struct ClientNetPlugin {
    pub mode: SessionMode,
    pub initial_world: Option<SimWorld>,
}

impl Plugin for ClientNetPlugin {
    fn build(&self, app: &mut App) {
        let session_state = NetSessionState::from_mode(self.mode.clone());
        app.insert_resource(session_state);

        if matches!(self.mode, SessionMode::Solo) {
            return;
        }

        if let SessionMode::Host { .. } = &self.mode {
            let host_world = self
                .initial_world
                .clone()
                .unwrap_or_else(|| app.world().resource::<LocalSimWorld>().world().clone());
            app.insert_resource(AuthoritativeSimWorld::new(host_world))
                .add_plugins(AuthoritativeServerPlugin);
        }

        app.add_systems(Startup, spawn_network_session)
            .add_systems(
                PreUpdate,
                (
                    handle_connection_state,
                    recv_join_rejected,
                    recv_world_snapshots,
                    recv_peer_roster,
                    recv_accepted_batches,
                    recv_checksum_reports,
                    recv_command_rejections,
                    recv_peer_cursors,
                )
                    .chain()
                    .after(MessageSystems::Receive),
            )
            .add_systems(
                Update,
                (
                    send_client_hello,
                    flush_outbound_commands.after(InputSystems),
                    send_local_cursor_throttled.after(update_hovered_tile),
                ),
            );
    }
}

fn spawn_network_session(mut commands: Commands, session: Res<NetSessionState>) {
    match &session.mode {
        SessionMode::Solo => {}
        SessionMode::Host { bind_addr, .. } => {
            let server_entity = spawn_netcode_udp_server(&mut commands, *bind_addr);
            // `Linked` ensures `TransportPlugin::buffer_send` routes `ServerMultiMessageSender`
            // payloads into `HostClient::buffer` without any UDP socket hop.
            let host_client = commands
                .spawn((
                    Name::new("HostClient"),
                    Client,
                    lightyear::prelude::server::LinkOf {
                        endpoint: server_entity,
                    },
                    Linked,
                ))
                .id();
            commands.trigger(Connect {
                entity: host_client,
            });
            info!("Started host-client session listening on {}", bind_addr);
        }
        SessionMode::Join {
            server_addr,
            client_id,
            ..
        } => {
            let auth = Authentication::Manual {
                server_addr: *server_addr,
                client_id: *client_id,
                private_key: DEV_PRIVATE_KEY,
                protocol_id: PROTOCOL_ID,
            };
            let netcode_config = lightyear::prelude::client::NetcodeConfig {
                client_timeout_secs: 5,
                ..Default::default()
            };
            let netcode_client = match NetcodeClient::new(auth, netcode_config) {
                Ok(client) => client,
                Err(err) => {
                    error!("Failed to initialize NetcodeClient: {err}");
                    return;
                }
            };
            let local_bind = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
            let client_entity = commands
                .spawn((
                    Name::new("RemoteUdpClient"),
                    Client,
                    LocalAddr(local_bind),
                    PeerAddr(*server_addr),
                    Link::default(),
                    netcode_client,
                    UdpIo::default(),
                ))
                .id();
            commands.trigger(Connect {
                entity: client_entity,
            });
            info!(
                "Connecting UDP client_id={} to host {}",
                client_id, server_addr
            );
        }
    }
}

fn handle_connection_state(
    disconnected_q: Query<&Disconnected, With<Client>>,
    connected_q: Query<(), (With<Client>, With<Connected>)>,
    mut session: ResMut<NetSessionState>,
    mut toast: ResMut<HudToast>,
) {
    if connected_q.is_empty() && !disconnected_q.is_empty() && session.hello_sent {
        session.hello_sent = false;
        session.has_snapshot = false;
        session.local_player_id = None;
        session.peers.clear();
        session.peer_cursors.clear();
        session.pending_batches.clear();
        session.pending_checksums.clear();
        session.last_sent_cursor = None;
        session.sync_status = SyncStatus::Connecting;
        if let Some(reason) = &session.last_join_rejection {
            toast.show(format!("Join rejected: {reason}"));
        } else if let Some(disc) = disconnected_q.iter().next() {
            toast.show(format!("Disconnected: {}", disc.reason));
        }
    }
}

type ConnectedClientFilter = (With<Client>, With<Connected>);
type JoinRejectedReceiverItem<'w> = (Entity, &'w mut MessageReceiver<JoinRejected>);

fn recv_join_rejected(
    mut commands: Commands,
    mut receivers_q: Query<JoinRejectedReceiverItem<'_>, ConnectedClientFilter>,
    mut session: ResMut<NetSessionState>,
    mut toast: ResMut<HudToast>,
) {
    for (entity, mut receiver) in &mut receivers_q {
        for rejected in receiver.receive() {
            error!("Server rejected join: {}", rejected.reason);
            session.last_join_rejection = Some(rejected.reason.clone());
            toast.show(format!("Join rejected: {}", rejected.reason));
            commands.trigger(Disconnect { entity });
        }
    }
}

fn send_client_hello(
    mut senders_q: Query<&mut MessageSender<ClientHello>, (With<Client>, With<Connected>)>,
    mut session: ResMut<NetSessionState>,
) {
    if session.hello_sent {
        return;
    }

    let Ok(mut sender) = senders_q.single_mut() else {
        return;
    };

    sender.send::<ReliableOrderedChannel>(ClientHello {
        name: session.local_name.clone(),
        mod_set_hash: session.local_mod_set_hash,
    });
    session.hello_sent = true;
}

fn flush_outbound_commands(
    mut pending: ResMut<PendingCommands>,
    mut senders_q: Query<&mut MessageSender<ClientCommandRequest>, (With<Client>, With<Connected>)>,
    mut session: ResMut<NetSessionState>,
    mut toast: ResMut<HudToast>,
) {
    if !session.is_networked() {
        return;
    }

    let mut sender_opt = senders_q.single_mut().ok();
    while let Some(queued) = pending.pop_front() {
        let Some(sender) = sender_opt.as_deref_mut() else {
            if !queued.suppress_occupied_toast {
                toast.show("Waiting for host connection");
            }
            continue;
        };
        if !session.has_snapshot {
            if !queued.suppress_occupied_toast {
                toast.show("Synchronizing world snapshot...");
            }
            continue;
        }

        let client_seq = session.allocate_seq();
        sender.send::<ReliableOrderedChannel>(ClientCommandRequest {
            client_seq,
            command: queued.cmd,
            suppress_occupied_toast: queued.suppress_occupied_toast,
        });
    }
}

fn send_local_cursor_throttled(
    time: Res<Time>,
    hovered: Res<HoveredTile>,
    mut senders_q: Query<&mut MessageSender<ClientCursorUpdate>, (With<Client>, With<Connected>)>,
    mut session: ResMut<NetSessionState>,
) {
    session.cursor_send_timer.tick(time.delta());
    if !session.cursor_send_timer.just_finished() || !session.has_snapshot {
        return;
    }

    let current = hovered.0.map(|pos| TilePos::new(pos.x, pos.y));
    if session.last_sent_cursor == Some(current) {
        return;
    }

    let Ok(mut sender) = senders_q.single_mut() else {
        return;
    };

    sender.send::<CursorUnreliableChannel>(ClientCursorUpdate { tile: current });
    session.last_sent_cursor = Some(current);
}

fn recv_world_snapshots(
    mut receivers_q: Query<&mut MessageReceiver<WorldSnapshot>, (With<Client>, With<Connected>)>,
    mut sim: ResMut<LocalSimWorld>,
    mut session: ResMut<NetSessionState>,
    mut logger: ResMut<JsonlDesyncLogger>,
    mut toast: ResMut<HudToast>,
) {
    for mut receiver in &mut receivers_q {
        for snapshot in receiver.receive() {
            match snapshot.restore_world() {
                Ok(restored) => {
                    let snap_tick = restored.tick();
                    sim.replace_from_snapshot(restored);
                    session.local_player_id = Some(snapshot.assigned_player_id);
                    session.has_snapshot = true;
                    session.last_join_rejection = None;
                    session.sync_status = SyncStatus::SyncOk {
                        last_verified_tick: snap_tick,
                    };
                    session.pending_batches.retain(|&tick, _| tick >= snap_tick);
                    session
                        .pending_checksums
                        .retain(|&tick, _| tick >= snap_tick);
                    if matches!(session.mode, SessionMode::Join { .. }) {
                        logger.set_peer_id(format!("P{}", snapshot.assigned_player_id.0));
                    }
                    replay_ready_batches(&mut sim, &mut session, &logger, &mut toast);
                }
                Err(err) => {
                    error!("Failed to restore WorldSnapshot: {err}");
                    let actual_hash = sim.world().state_hash();
                    session.sync_status = SyncStatus::Desync {
                        tick: snapshot.tick,
                        expected_hash: snapshot.state_hash,
                        actual_hash,
                    };
                    toast.show(format!("Snapshot error: {err}"));
                }
            }
        }
    }
}

fn recv_peer_roster(
    mut receivers_q: Query<&mut MessageReceiver<PeerRoster>, (With<Client>, With<Connected>)>,
    mut session: ResMut<NetSessionState>,
    mut logger: ResMut<JsonlDesyncLogger>,
) {
    for mut receiver in &mut receivers_q {
        for roster in receiver.receive() {
            session.peers = roster.peers;
            let active_ids: Vec<PlayerId> = session.peers.iter().map(|p| p.player_id).collect();
            session
                .peer_cursors
                .retain(|player_id, _| active_ids.contains(player_id));
            if let Some(local_id) = session.local_player_id
                && let Some(local_peer) = session.peers.iter().find(|p| p.player_id == local_id)
                && matches!(session.mode, SessionMode::Join { .. })
            {
                logger.set_peer_id(local_peer.name.clone());
            }
        }
    }
}

fn recv_accepted_batches(
    mut receivers_q: Query<
        &mut MessageReceiver<AcceptedCommandBatch>,
        (With<Client>, With<Connected>),
    >,
    mut sim: ResMut<LocalSimWorld>,
    mut session: ResMut<NetSessionState>,
    logger: Res<JsonlDesyncLogger>,
    mut toast: ResMut<HudToast>,
) {
    let mut received_any = false;
    for mut receiver in &mut receivers_q {
        for batch in receiver.receive() {
            if !session.has_snapshot || batch.tick >= sim.world().tick() {
                session.pending_batches.insert(batch.tick, batch.commands);
                received_any = true;
            }
        }
    }
    if received_any && session.has_snapshot {
        replay_ready_batches(&mut sim, &mut session, &logger, &mut toast);
    }
}

fn recv_checksum_reports(
    mut receivers_q: Query<&mut MessageReceiver<ChecksumReport>, (With<Client>, With<Connected>)>,
    sim: Res<LocalSimWorld>,
    mut session: ResMut<NetSessionState>,
    mut toast: ResMut<HudToast>,
) {
    let mut received_any = false;
    for mut receiver in &mut receivers_q {
        for report in receiver.receive() {
            if !session.has_snapshot || report.tick >= sim.world().tick() {
                session
                    .pending_checksums
                    .insert(report.tick, report.state_hash);
                received_any = true;
            }
        }
    }
    if received_any && session.has_snapshot {
        verify_current_tick_checksum(&sim, &mut session, &mut toast);
    }
}

fn recv_command_rejections(
    mut receivers_q: Query<&mut MessageReceiver<CommandRejected>, (With<Client>, With<Connected>)>,
    mut session: ResMut<NetSessionState>,
    mut toast: ResMut<HudToast>,
) {
    for mut receiver in &mut receivers_q {
        for rejected in receiver.receive() {
            session.last_rejected_error = Some(rejected.error);
            if matches!(rejected.error, CommandError::TileOccupied { .. })
                && rejected.suppress_occupied_toast
            {
                continue;
            }
            toast.show(rejected.error.to_string());
        }
    }
}

fn recv_peer_cursors(
    mut receivers_q: Query<&mut MessageReceiver<PeerCursorBatch>, (With<Client>, With<Connected>)>,
    mut session: ResMut<NetSessionState>,
) {
    for mut receiver in &mut receivers_q {
        for batch in receiver.receive() {
            for cursor in batch.cursors {
                if Some(cursor.player_id) == session.local_player_id {
                    continue;
                }
                match cursor.tile {
                    Some(pos) => {
                        session.peer_cursors.insert(cursor.player_id, pos);
                    }
                    None => {
                        session.peer_cursors.remove(&cursor.player_id);
                    }
                }
            }
        }
    }
}

fn replay_ready_batches(
    sim: &mut LocalSimWorld,
    session: &mut NetSessionState,
    logger: &JsonlDesyncLogger,
    toast: &mut HudToast,
) {
    verify_current_tick_checksum(sim, session, toast);

    loop {
        let current_tick = sim.world().tick();
        let Some(commands) = session.pending_batches.remove(&current_tick) else {
            break;
        };

        for accepted in &commands {
            if let Err(err) =
                sim.apply_replicated_command(current_tick, accepted.player_id, accepted.command)
            {
                error!(
                    "Client replay error at tick {} for {:?}: {err}",
                    current_tick.0, accepted.player_id
                );
                let actual_hash = sim.world().state_hash();
                session.sync_status = SyncStatus::Desync {
                    tick: current_tick,
                    expected_hash: [0; 32],
                    actual_hash,
                };
                toast.show(format!("DESYNC @ tick {}: {err}", current_tick.0));
                return;
            }
        }

        sim.step_replicated();
        let post_step_tick = sim.world().tick();
        let state_hash = sim.world().state_hash();

        // In `--host` mode, `AuthoritativeServerPlugin` already records one row per tick as `"host"`.
        if matches!(session.mode, SessionMode::Join { .. }) {
            let cmd_hash = command_batch_hash(current_tick, &commands);
            logger.record(u64::from(post_step_tick.0), cmd_hash, state_hash);
        }

        verify_current_tick_checksum(sim, session, toast);
    }

    let head_tick = sim.world().tick();
    session.pending_batches.retain(|&tick, _| tick >= head_tick);
    session
        .pending_checksums
        .retain(|&tick, _| tick >= head_tick);
}

fn verify_current_tick_checksum(
    sim: &LocalSimWorld,
    session: &mut NetSessionState,
    toast: &mut HudToast,
) {
    let tick = sim.world().tick();
    let Some(expected_hash) = session.pending_checksums.remove(&tick) else {
        return;
    };

    let actual_hash = sim.world().state_hash();
    if actual_hash == expected_hash {
        if !matches!(session.sync_status, SyncStatus::Desync { .. }) {
            session.sync_status = SyncStatus::SyncOk {
                last_verified_tick: tick,
            };
        }
    } else {
        error!("DESYNC at tick {}: host hash != local hash", tick.0);
        session.sync_status = SyncStatus::Desync {
            tick,
            expected_hash,
            actual_hash,
        };
        toast.show(format!("DESYNC detected at tick {}", tick.0));
    }
}
