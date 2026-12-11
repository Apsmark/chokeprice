// SPDX-License-Identifier: MPL-2.0
//! Shared authoritative Lightyear 0.31 server simulation plugin.
//!
//! Reused identically by `server_headless` (dedicated headless server) and
//! `client_bevy --host` (host-client co-op session) so command validation,
//! deterministic ordering, snapshots, checksums, and cursor routing never diverge.

use core::fmt;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use lightyear::connection::client::Disconnecting;
use lightyear::connection::host::HostClient;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use net_protocol::{
    AcceptedCommand, AcceptedCommandBatch, CHECKSUM_INTERVAL_TICKS, CURSOR_SEND_INTERVAL,
    ChecksumReport, ClientCommandRequest, ClientCursorUpdate, ClientHello, CommandRejected,
    CursorUnreliableChannel, DEV_PRIVATE_KEY, DesyncLogRole, JoinRejected, JsonlDesyncLogger,
    PROTOCOL_ID, PeerCursor, PeerCursorBatch, PeerDescriptor, PeerRoster, ReliableOrderedChannel,
    WorldSnapshot, blake3_hex, command_batch_hash, peer_color_for_id, sanitize_peer_name,
};
use sim_core::{
    ModStamp, PlayerCommand, PlayerId, SaveError, SaveHeader, SimWorld, TilePos,
    compute_mod_set_hash, decode_save, vanilla_mod_set_hash,
};

/// Authoritative server `SimWorld` wrapper.
///
/// Keeping `world` private enforces that all state changes flow strictly through
/// `SimWorld::apply_command` and `SimWorld::step` in `step_authoritative_sim`.
#[derive(Resource)]
pub struct AuthoritativeSimWorld {
    world: SimWorld,
}

impl AuthoritativeSimWorld {
    pub fn new(world: SimWorld) -> Self {
        Self { world }
    }

    /// Read-only view of the authoritative simulation world.
    pub fn world(&self) -> &SimWorld {
        &self.world
    }
}

/// Authoritative mod-set digest enforced against incoming `ClientHello` handshakes.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerModPolicy {
    pub required_mod_set_hash: [u8; 32],
}

impl Default for ServerModPolicy {
    fn default() -> Self {
        Self {
            required_mod_set_hash: vanilla_mod_set_hash(),
        }
    }
}

/// Marker attached to a connected `ClientOf` entity after its initial `WorldSnapshot` is queued.
#[derive(Component, Debug, Clone, Copy)]
pub struct WelcomedPeer {
    pub player_id: PlayerId,
}

/// Marker attached to a `ClientOf` entity rejected during handshake while `JoinRejected` flushes.
#[derive(Component, Debug, Clone, Copy)]
struct RejectedPeer {
    remaining_grace_ticks: u8,
}

/// Server-tracked metadata for one connected co-op peer.
#[derive(Clone, Debug)]
pub struct ConnectedPeer {
    pub entity: Entity,
    pub player_id: PlayerId,
    pub name: String,
    pub color_rgb: [u8; 3],
    pub cursor: Option<TilePos>,
}

/// Deterministic registry of active peers ordered by `PlayerId`.
#[derive(Resource)]
pub struct ConnectedPeerRegistry {
    next_player_id: u16,
    by_entity: BTreeMap<Entity, PlayerId>,
    peers: BTreeMap<PlayerId, ConnectedPeer>,
    roster_dirty: bool,
    cursors_dirty: bool,
}

impl Default for ConnectedPeerRegistry {
    fn default() -> Self {
        Self {
            next_player_id: 1,
            by_entity: BTreeMap::new(),
            peers: BTreeMap::new(),
            roster_dirty: false,
            cursors_dirty: false,
        }
    }
}

impl ConnectedPeerRegistry {
    fn allocate_player_id(&mut self) -> PlayerId {
        let id = PlayerId(self.next_player_id);
        self.next_player_id = self.next_player_id.saturating_add(1);
        id
    }

    /// Current connected peer count.
    pub fn len(&self) -> usize {
        self.peers.len()
    }

    /// Returns `true` when zero peers are connected.
    pub fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }

    /// Snapshot of connected peer descriptors sorted by `PlayerId`.
    pub fn peers_sorted(&self) -> Vec<PeerDescriptor> {
        self.peers
            .values()
            .map(|peer| PeerDescriptor {
                player_id: peer.player_id,
                name: peer.name.clone(),
                color_rgb: peer.color_rgb,
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
struct QueuedServerCommand {
    entity: Entity,
    player_id: PlayerId,
    client_seq: u32,
    arrival_order: u64,
    command: PlayerCommand,
    suppress_occupied_toast: bool,
}

/// Commands received in `PreUpdate` awaiting deterministic ordering in the next 10 Hz `FixedUpdate`.
#[derive(Resource, Default)]
struct ServerCommandInbox {
    queue: Vec<QueuedServerCommand>,
    next_arrival_order: u64,
}

impl ServerCommandInbox {
    fn push(&mut self, entity: Entity, player_id: PlayerId, req: ClientCommandRequest) {
        let arrival_order = self.next_arrival_order;
        self.next_arrival_order = self.next_arrival_order.saturating_add(1);
        self.queue.push(QueuedServerCommand {
            entity,
            player_id,
            client_seq: req.client_seq,
            arrival_order,
            command: req.command,
            suppress_occupied_toast: req.suppress_occupied_toast,
        });
    }
}

#[derive(Resource)]
struct CursorBroadcastTimer(Timer);

impl Default for CursorBroadcastTimer {
    fn default() -> Self {
        Self(Timer::new(CURSOR_SEND_INTERVAL, TimerMode::Repeating))
    }
}

/// Errors produced when loading a `.cpsave` file for authoritative server hosting.
#[derive(Debug)]
pub enum ServerSaveLoadError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Decode(SaveError),
    ModMismatch {
        expected_hash: [u8; 32],
        found_hash: [u8; 32],
    },
}

impl fmt::Display for ServerSaveLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "failed to read save file {}: {source}", path.display())
            }
            Self::Decode(err) => write!(f, "corrupt or incompatible save: {err}"),
            Self::ModMismatch {
                expected_hash,
                found_hash,
            } => write!(
                f,
                "save active mod set ({}) does not match server enabled mods ({})",
                &blake3_hex(found_hash)[..12],
                &blake3_hex(expected_hash)[..12]
            ),
        }
    }
}

impl std::error::Error for ServerSaveLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Decode(err) => Some(err),
            Self::ModMismatch { .. } => None,
        }
    }
}

/// Probe whether `bind_addr` can be bound as a UDP socket before spawning `NetcodeServer`.
///
/// Lightyear's `UdpEndpointPlugin` handles `LinkStart` bind errors via Bevy's fallible observer
/// handler (which panics by default on `AddrInUse` or `PermissionDenied`). Probing beforehand lets
/// both CLI and UI callers surface bind errors gracefully.
pub fn check_udp_port_bindable(bind_addr: SocketAddr) -> Result<(), std::io::Error> {
    UdpSocket::bind(bind_addr).map(drop)
}

/// Decode, `blake3`-verify, and mod-check a `.cpsave` file into [`AuthoritativeSimWorld`] and [`ServerModPolicy`].
///
/// # Errors
///
/// Returns [`ServerSaveLoadError`] if reading, decoding, checksum verification, or mod-set parity fails.
pub fn load_authoritative_save_from_path(
    path: &Path,
    local_mods: &[ModStamp],
) -> Result<(SaveHeader, AuthoritativeSimWorld, ServerModPolicy), ServerSaveLoadError> {
    let bytes = fs::read(path).map_err(|source| ServerSaveLoadError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let (header, world) = decode_save(&bytes).map_err(ServerSaveLoadError::Decode)?;
    let expected_hash = compute_mod_set_hash(local_mods);
    let found_hash = compute_mod_set_hash(&header.active_mods);
    if expected_hash != found_hash {
        return Err(ServerSaveLoadError::ModMismatch {
            expected_hash,
            found_hash,
        });
    }
    let policy = ServerModPolicy {
        required_mod_set_hash: found_hash,
    };
    Ok((header, AuthoritativeSimWorld::new(world), policy))
}

/// Spawn a Netcode UDP server entity listening on `bind_addr` and trigger `Start`.
pub fn spawn_netcode_udp_server(commands: &mut Commands, bind_addr: SocketAddr) -> Entity {
    let mut netcode_config = lightyear::prelude::server::NetcodeConfig::default()
        .with_protocol_id(PROTOCOL_ID)
        .with_key(DEV_PRIVATE_KEY);
    // Allow clients connecting to 127.0.0.1 or a LAN IP when binding to 0.0.0.0.
    netcode_config.server_addr_check = false;

    let server_entity = commands
        .spawn((
            NetcodeServer::new(netcode_config),
            LocalAddr(bind_addr),
            ServerUdpIo,
        ))
        .id();
    commands.trigger(Start {
        entity: server_entity,
    });
    server_entity
}

/// Reset transient peer registry, command inbox, and cursor timer for a fresh Host session.
pub fn reset_authoritative_server_resources(commands: &mut Commands) {
    commands.insert_resource(ConnectedPeerRegistry::default());
    commands.insert_resource(ServerCommandInbox::default());
    commands.insert_resource(CursorBroadcastTimer::default());
}

/// Remove [`AuthoritativeSimWorld`] (putting [`AuthoritativeServerPlugin`] into dormant mode)
/// and reset all server session resources cleanly.
pub fn teardown_authoritative_server(commands: &mut Commands) {
    commands.remove_resource::<AuthoritativeSimWorld>();
    commands.insert_resource(ServerModPolicy::default());
    reset_authoritative_server_resources(commands);
}

/// Authoritative simulation and command-replication plugin for Lightyear 0.31 servers.
///
/// Systems remain dormant whenever [`AuthoritativeSimWorld`] is absent so `client_bevy` can
/// register this plugin unconditionally at `App` build time and spin up Host mode on demand.
pub struct AuthoritativeServerPlugin;

impl Plugin for AuthoritativeServerPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<JsonlDesyncLogger>() {
            app.insert_resource(JsonlDesyncLogger::disabled(
                DesyncLogRole::HeadlessServer,
                "server",
            ));
        }

        app.init_resource::<ConnectedPeerRegistry>()
            .init_resource::<ServerModPolicy>()
            .init_resource::<ServerCommandInbox>()
            .init_resource::<CursorBroadcastTimer>()
            .add_systems(
                PreUpdate,
                (
                    prune_disconnected_peers,
                    handle_client_hello,
                    drain_client_commands,
                    drain_client_cursors,
                    broadcast_roster_if_dirty,
                )
                    .chain()
                    .after(MessageSystems::Receive)
                    .run_if(resource_exists::<AuthoritativeSimWorld>),
            )
            .add_systems(
                FixedUpdate,
                (step_authoritative_sim, evict_rejected_peers)
                    .run_if(resource_exists::<AuthoritativeSimWorld>),
            )
            .add_systems(
                Update,
                broadcast_cursors_throttled.run_if(resource_exists::<AuthoritativeSimWorld>),
            );
    }
}

type ActivePeerFilter = (
    With<ClientOf>,
    With<Connected>,
    Without<Disconnected>,
    Without<Disconnecting>,
);
type ConnectedPeerFilter = (With<ClientOf>, With<Connected>, Without<RejectedPeer>);
type ConnectedHelloFilter = (
    With<ClientOf>,
    With<Connected>,
    Without<Disconnected>,
    Without<Disconnecting>,
);
type HelloReceiverItem<'w> = (
    Entity,
    &'w mut MessageReceiver<ClientHello>,
    Option<&'w WelcomedPeer>,
    Has<RejectedPeer>,
);
type EvictRejectedItem<'w> = (Entity, &'w mut RejectedPeer, Has<HostClient>);
type EvictRejectedFilter = (With<ClientOf>, Without<Disconnecting>);

fn active_welcomed_entities(
    registry: &ConnectedPeerRegistry,
    alive_q: &Query<Entity, ActivePeerFilter>,
) -> BTreeSet<Entity> {
    registry
        .by_entity
        .keys()
        .copied()
        .filter(|entity| alive_q.get(*entity).is_ok())
        .collect()
}

fn prune_disconnected_peers(
    alive_q: Query<Entity, ActivePeerFilter>,
    mut registry: ResMut<ConnectedPeerRegistry>,
) {
    let dead: Vec<Entity> = registry
        .by_entity
        .keys()
        .copied()
        .filter(|entity| alive_q.get(*entity).is_err())
        .collect();

    for entity in dead {
        if let Some(player_id) = registry.by_entity.remove(&entity) {
            if let Some(removed) = registry.peers.remove(&player_id) {
                info!(
                    "Peer disconnected: {} (PlayerId({}))",
                    removed.name, player_id.0
                );
            }
            registry.roster_dirty = true;
            registry.cursors_dirty = true;
        }
    }
}

fn handle_client_hello(
    mut commands: Commands,
    mut receivers_q: Query<HelloReceiverItem<'_>, ConnectedHelloFilter>,
    sim: Res<AuthoritativeSimWorld>,
    mod_policy: Res<ServerModPolicy>,
    mut registry: ResMut<ConnectedPeerRegistry>,
    mut sender: ServerMultiMessageSender,
) {
    let mut incoming: Vec<(Entity, ClientHello, bool, bool)> = Vec::new();
    for (entity, mut receiver, welcomed, is_rejected) in &mut receivers_q {
        for hello in receiver.receive() {
            incoming.push((entity, hello, welcomed.is_some(), is_rejected));
        }
    }
    incoming.sort_by_key(|(entity, _, _, _)| *entity);

    let mut just_welcomed = BTreeSet::new();
    let mut just_rejected = BTreeSet::new();

    for (entity, hello, was_welcomed, was_rejected) in incoming {
        if was_rejected || just_rejected.contains(&entity) {
            continue;
        }

        if hello.mod_set_hash != mod_policy.required_mod_set_hash {
            if !was_welcomed && !just_welcomed.contains(&entity) {
                let client_hex = blake3_hex(&hello.mod_set_hash);
                let server_hex = blake3_hex(&mod_policy.required_mod_set_hash);
                let reason = format!(
                    "Mod set mismatch (client {}, server {})",
                    &client_hex[..12],
                    &server_hex[..12]
                );
                let rejection = JoinRejected {
                    reason: reason.clone(),
                };
                if let Err(err) = sender
                    .send_to_entities::<JoinRejected, ReliableOrderedChannel>(&rejection, [entity])
                {
                    error!("Failed to send JoinRejected to {entity:?}: {err}");
                }
                warn!("Rejected peer {entity:?}: {reason}");
                commands.entity(entity).insert(RejectedPeer {
                    remaining_grace_ticks: 5,
                });
                just_rejected.insert(entity);
            }
            continue;
        }

        if was_welcomed || just_welcomed.contains(&entity) {
            if let Some(&player_id) = registry.by_entity.get(&entity) {
                let clean = sanitize_peer_name(&hello.name, player_id);
                if let Some(peer) = registry.peers.get_mut(&player_id)
                    && peer.name != clean
                {
                    info!(
                        "Peer PlayerId({}) set display name to '{}'",
                        player_id.0, clean
                    );
                    peer.name = clean;
                    registry.roster_dirty = true;
                }
            }
            continue;
        }

        let player_id = registry.allocate_player_id();
        let name = sanitize_peer_name(&hello.name, player_id);
        let color_rgb = peer_color_for_id(player_id);

        let snapshot = match WorldSnapshot::from_world(player_id, sim.world()) {
            Ok(snapshot) => snapshot,
            Err(err) => {
                error!(
                    "Failed to serialize WorldSnapshot for PlayerId({}): {err}",
                    player_id.0
                );
                continue;
            }
        };

        if let Err(err) =
            sender.send_to_entities::<WorldSnapshot, ReliableOrderedChannel>(&snapshot, [entity])
        {
            error!("Failed to send WorldSnapshot to {entity:?}: {err}");
            continue;
        }

        info!(
            "Welcomed peer {} (PlayerId({})) at tick {}",
            name,
            player_id.0,
            sim.world().tick().0
        );

        registry.by_entity.insert(entity, player_id);
        registry.peers.insert(
            player_id,
            ConnectedPeer {
                entity,
                player_id,
                name,
                color_rgb,
                cursor: None,
            },
        );
        registry.roster_dirty = true;
        registry.cursors_dirty = true;

        commands.entity(entity).insert(WelcomedPeer { player_id });
        just_welcomed.insert(entity);
    }
}

fn evict_rejected_peers(
    mut commands: Commands,
    mut rejected_q: Query<EvictRejectedItem<'_>, EvictRejectedFilter>,
) {
    for (entity, mut rejected, is_host_client) in &mut rejected_q {
        if rejected.remaining_grace_ticks == 0 {
            if is_host_client {
                commands.trigger(Disconnect { entity });
            } else {
                commands.entity(entity).insert(Disconnecting);
            }
        } else {
            rejected.remaining_grace_ticks = rejected.remaining_grace_ticks.saturating_sub(1);
        }
    }
}

fn drain_client_commands(
    mut receivers_q: Query<
        (Entity, &mut MessageReceiver<ClientCommandRequest>),
        ConnectedPeerFilter,
    >,
    registry: Res<ConnectedPeerRegistry>,
    mut inbox: ResMut<ServerCommandInbox>,
) {
    for (entity, mut receiver) in &mut receivers_q {
        let Some(&player_id) = registry.by_entity.get(&entity) else {
            // Drain anyway so buffers stay tidy if peer is disconnecting.
            for _ in receiver.receive() {}
            continue;
        };
        for req in receiver.receive() {
            inbox.push(entity, player_id, req);
        }
    }
}

fn drain_client_cursors(
    mut receivers_q: Query<(Entity, &mut MessageReceiver<ClientCursorUpdate>), ConnectedPeerFilter>,
    mut registry: ResMut<ConnectedPeerRegistry>,
) {
    for (entity, mut receiver) in &mut receivers_q {
        let Some(&player_id) = registry.by_entity.get(&entity) else {
            for _ in receiver.receive() {}
            continue;
        };
        let mut latest: Option<Option<TilePos>> = None;
        for update in receiver.receive() {
            latest = Some(update.tile);
        }
        if let Some(tile) = latest
            && let Some(peer) = registry.peers.get_mut(&player_id)
            && peer.cursor != tile
        {
            peer.cursor = tile;
            registry.cursors_dirty = true;
        }
    }
}

fn broadcast_roster_if_dirty(
    alive_q: Query<Entity, ActivePeerFilter>,
    mut registry: ResMut<ConnectedPeerRegistry>,
    mut sender: ServerMultiMessageSender,
) {
    if !registry.roster_dirty {
        return;
    }

    let targets = active_welcomed_entities(&registry, &alive_q);
    if targets.is_empty() {
        return;
    }

    let roster = PeerRoster {
        peers: registry.peers_sorted(),
    };
    if let Err(err) =
        sender.send_to_entities::<PeerRoster, ReliableOrderedChannel>(&roster, &targets)
    {
        error!("Failed to broadcast PeerRoster: {err}");
        return;
    }
    registry.roster_dirty = false;
}

fn step_authoritative_sim(
    alive_q: Query<Entity, ActivePeerFilter>,
    mut sim: ResMut<AuthoritativeSimWorld>,
    mut inbox: ResMut<ServerCommandInbox>,
    registry: Res<ConnectedPeerRegistry>,
    logger: Res<JsonlDesyncLogger>,
    mut sender: ServerMultiMessageSender,
) {
    let mut queued = core::mem::take(&mut inbox.queue);
    // Deterministic ordering within the tick: (PlayerId, client_seq, arrival_order).
    queued.sort_by_key(|item| (item.player_id, item.client_seq, item.arrival_order));

    let tick = sim.world.tick();
    let mut accepted = Vec::new();

    for item in queued {
        match sim.world.apply_command(tick, item.player_id, item.command) {
            Ok(_event) => {
                accepted.push(AcceptedCommand {
                    player_id: item.player_id,
                    command: item.command,
                });
            }
            Err(error) => {
                if alive_q.get(item.entity).is_ok() {
                    let rejection = CommandRejected {
                        tick,
                        error,
                        suppress_occupied_toast: item.suppress_occupied_toast,
                    };
                    if let Err(err) = sender
                        .send_to_entities::<CommandRejected, ReliableOrderedChannel>(
                            &rejection,
                            [item.entity],
                        )
                    {
                        error!(
                            "Failed to send targeted CommandRejected to {:?}: {err}",
                            item.entity
                        );
                    }
                }
            }
        }
    }

    sim.world.step();

    let next_tick = sim.world.tick();
    let cmd_hash = command_batch_hash(tick, &accepted);
    let state_hash = sim.world.state_hash();
    logger.record(u64::from(next_tick.0), cmd_hash, state_hash);

    let targets = active_welcomed_entities(&registry, &alive_q);
    if targets.is_empty() {
        return;
    }

    let batch = AcceptedCommandBatch {
        tick,
        commands: accepted,
    };
    if let Err(err) =
        sender.send_to_entities::<AcceptedCommandBatch, ReliableOrderedChannel>(&batch, &targets)
    {
        error!(
            "Failed to broadcast AcceptedCommandBatch at tick {}: {err}",
            tick.0
        );
    }

    if next_tick.0.is_multiple_of(CHECKSUM_INTERVAL_TICKS) {
        let report = ChecksumReport {
            tick: next_tick,
            state_hash,
        };
        if let Err(err) =
            sender.send_to_entities::<ChecksumReport, ReliableOrderedChannel>(&report, &targets)
        {
            error!(
                "Failed to broadcast ChecksumReport at tick {}: {err}",
                next_tick.0
            );
        }
    }
}

fn broadcast_cursors_throttled(
    time: Res<Time>,
    alive_q: Query<Entity, ActivePeerFilter>,
    mut timer: ResMut<CursorBroadcastTimer>,
    mut registry: ResMut<ConnectedPeerRegistry>,
    mut sender: ServerMultiMessageSender,
) {
    timer.0.tick(time.delta());
    if !timer.0.just_finished() || !registry.cursors_dirty {
        return;
    }

    let targets = active_welcomed_entities(&registry, &alive_q);
    if targets.is_empty() {
        return;
    }

    let batch = PeerCursorBatch {
        cursors: registry
            .peers
            .values()
            .map(|peer| PeerCursor {
                player_id: peer.player_id,
                tile: peer.cursor,
            })
            .collect(),
    };
    if let Err(err) =
        sender.send_to_entities::<PeerCursorBatch, CursorUnreliableChannel>(&batch, &targets)
    {
        error!("Failed to broadcast PeerCursorBatch: {err}");
        return;
    }
    registry.cursors_dirty = false;
}
