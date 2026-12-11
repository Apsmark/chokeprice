// SPDX-License-Identifier: MPL-2.0
//! Lightyear 0.31 client/host-client wiring, lockstep command replay, and peer cursor presence.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use lightyear::prelude::client::*;
use lightyear::prelude::server::Stop;
use lightyear::prelude::*;
use net_protocol::{
    AcceptedCommand, AcceptedCommandBatch, CURSOR_SEND_INTERVAL, ChecksumReport,
    ClientCommandRequest, ClientCursorUpdate, ClientHello, CommandRejected,
    CursorUnreliableChannel, DEV_PRIVATE_KEY, DesyncLogRole, JoinRejected, JsonlDesyncLogger,
    PROTOCOL_ID, PeerCursorBatch, PeerDescriptor, PeerRoster, ReliableOrderedChannel,
    WorldSnapshot, command_batch_hash,
};
use server_headless::{
    AuthoritativeSimWorld, ServerModPolicy, check_udp_port_bindable,
    reset_authoritative_server_resources, spawn_netcode_udp_server, teardown_authoritative_server,
};
use sim_core::{CommandError, PlayerId, Tick, TilePos, vanilla_mod_set_hash};

use crate::cli::LaunchMode;
use crate::input::InputSystems;
use crate::map::{HoveredTile, update_hovered_tile};
use crate::sim::{HudToast, LocalSimWorld, PendingCommands};
use crate::state::{ActiveSessionConfig, AppState, InGameEnterSet, MenuScreen};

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
            LaunchMode::MainMenu | LaunchMode::Solo => Self::Solo,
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
    saw_connecting: bool,
}

impl Default for NetSessionState {
    fn default() -> Self {
        Self::from_mode(SessionMode::Solo)
    }
}

impl NetSessionState {
    pub fn from_mode(mode: SessionMode) -> Self {
        Self::from_mode_with_mod_hash(mode, vanilla_mod_set_hash())
    }

    pub fn from_mode_with_mod_hash(mode: SessionMode, local_mod_set_hash: [u8; 32]) -> Self {
        let (local_name, sync_status) = match &mode {
            SessionMode::Solo => ("Solo".to_owned(), SyncStatus::Solo),
            SessionMode::Host { name, .. } => (name.clone(), SyncStatus::Connecting),
            SessionMode::Join { name, .. } => (name.clone(), SyncStatus::Connecting),
        };

        Self {
            mode,
            local_player_id: None,
            local_name,
            local_mod_set_hash,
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
            saw_connecting: false,
        }
    }

    pub fn is_networked(&self) -> bool {
        !matches!(self.mode, SessionMode::Solo)
    }

    pub const fn hello_sent_flag(&self) -> bool {
        self.hello_sent
    }

    fn allocate_seq(&mut self) -> u32 {
        let seq = self.next_client_seq;
        self.next_client_seq = self.next_client_seq.saturating_add(1);
        seq
    }
}

/// Maximum time in seconds allowed for the `AppState::Connecting` handshake before aborting.
pub const CONNECTING_TIMEOUT_SECS: f32 = 5.0;

/// Watchdog timer guarding [`AppState::Connecting`] against hung or unreachable hosts.
#[derive(Resource, Debug, Clone)]
pub struct ConnectingWatchdog {
    pub timer: Timer,
}

impl Default for ConnectingWatchdog {
    fn default() -> Self {
        let mut timer = Timer::from_seconds(CONNECTING_TIMEOUT_SECS, TimerMode::Once);
        timer.pause();
        Self { timer }
    }
}

impl ConnectingWatchdog {
    /// Reset and arm the 5-second handshake timeout.
    pub fn restart(&mut self) {
        self.timer = Timer::from_seconds(CONNECTING_TIMEOUT_SECS, TimerMode::Once);
    }

    #[must_use]
    pub fn elapsed_secs(&self) -> f32 {
        self.timer.elapsed_secs()
    }

    #[must_use]
    pub fn duration_secs(&self) -> f32 {
        self.timer.duration().as_secs_f32()
    }
}

/// Persistent error banner reason carried back to [`MenuScreen::Multiplayer`] on abort/failure.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct ConnectionFailureNotice(pub Option<String>);

/// Route a failed, rejected, timed-out, or canceled connection back to `MenuScreen::Multiplayer`.
pub(crate) fn abort_connecting_to_multiplayer(
    reason: impl Into<String>,
    notice: &mut ConnectionFailureNotice,
    toast: &mut HudToast,
    next_app_state: &mut NextState<AppState>,
    next_menu_screen: Option<&mut NextState<MenuScreen>>,
) {
    let msg = reason.into();
    notice.0 = Some(msg.clone());
    toast.error(msg);
    next_app_state.set_if_different(AppState::MainMenu);
    if let Some(next_menu) = next_menu_screen {
        next_menu.set_if_different(MenuScreen::Multiplayer);
    }
}

/// Plugin configuring dynamic Lightyear 0.31 client/host-client systems and lockstep replay.
pub struct ClientNetPlugin;

impl Plugin for ClientNetPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NetSessionState>()
            .init_resource::<ConnectingWatchdog>()
            .init_resource::<ConnectionFailureNotice>()
            .add_systems(OnEnter(AppState::Connecting), start_joining_session)
            .add_systems(
                OnEnter(AppState::InGame),
                prepare_ingame_session.in_set(InGameEnterSet::PrepareSession),
            )
            .add_systems(OnExit(AppState::InGame), teardown_network_session)
            .add_systems(
                OnTransition {
                    exited: AppState::Connecting,
                    entered: AppState::MainMenu,
                },
                teardown_network_session,
            )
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
                    .after(MessageSystems::Receive)
                    .run_if(
                        (in_state(AppState::Connecting).or_else(in_state(AppState::InGame)))
                            .and_then(is_networked_session),
                    ),
            )
            .add_systems(
                Update,
                (
                    tick_connecting_watchdog.run_if(in_state(AppState::Connecting)),
                    send_client_hello.run_if(
                        (in_state(AppState::Connecting).or_else(in_state(AppState::InGame)))
                            .and_then(is_networked_session),
                    ),
                    flush_outbound_commands
                        .after(InputSystems)
                        .run_if(in_state(AppState::InGame).and_then(is_networked_session)),
                    send_local_cursor_throttled
                        .after(update_hovered_tile)
                        .run_if(in_state(AppState::InGame).and_then(is_networked_session)),
                ),
            );
    }
}

fn is_networked_session(session: Res<NetSessionState>) -> bool {
    session.is_networked()
}

#[allow(clippy::too_many_arguments)]
fn start_joining_session(
    mut commands: Commands,
    config: Res<ActiveSessionConfig>,
    mut session: ResMut<NetSessionState>,
    mut watchdog: ResMut<ConnectingWatchdog>,
    mut notice: ResMut<ConnectionFailureNotice>,
    mut logger: ResMut<JsonlDesyncLogger>,
    mut toast: ResMut<HudToast>,
    mut next_app_state: ResMut<NextState<AppState>>,
    mut next_menu_screen: Option<ResMut<NextState<MenuScreen>>>,
) {
    let SessionMode::Join {
        server_addr,
        name,
        client_id,
    } = &config.mode
    else {
        warn!("Entered AppState::Connecting without SessionMode::Join; returning to MainMenu");
        next_app_state.set_if_different(AppState::MainMenu);
        return;
    };

    watchdog.restart();
    notice.0 = None;
    *session =
        NetSessionState::from_mode_with_mod_hash(config.mode.clone(), config.required_mod_set_hash);
    logger.set_role(DesyncLogRole::Client);
    logger.set_peer_id(name.clone());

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
            abort_connecting_to_multiplayer(
                format!("Failed to initialize client for {server_addr}: {err}"),
                &mut notice,
                &mut toast,
                &mut next_app_state,
                next_menu_screen.as_deref_mut(),
            );
            return;
        }
    };

    let local_bind = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
    if let Err(err) = check_udp_port_bindable(local_bind) {
        error!("Failed to bind local UDP socket for join: {err}");
        abort_connecting_to_multiplayer(
            format!("Failed to open local UDP socket: {err}"),
            &mut notice,
            &mut toast,
            &mut next_app_state,
            next_menu_screen.as_deref_mut(),
        );
        return;
    }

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

#[allow(clippy::too_many_arguments)]
fn prepare_ingame_session(
    mut commands: Commands,
    config: Res<ActiveSessionConfig>,
    mut sim: ResMut<LocalSimWorld>,
    mut session: ResMut<NetSessionState>,
    mut notice: ResMut<ConnectionFailureNotice>,
    mut logger: ResMut<JsonlDesyncLogger>,
    mut toast: ResMut<HudToast>,
    mut next_app_state: ResMut<NextState<AppState>>,
    mut next_menu_screen: Option<ResMut<NextState<MenuScreen>>>,
) {
    match &config.mode {
        SessionMode::Solo => {
            let world = config.build_world();
            sim.replace_world(world);
            *session = NetSessionState::from_mode_with_mod_hash(
                SessionMode::Solo,
                config.required_mod_set_hash,
            );
            logger.set_role(DesyncLogRole::Host);
            logger.set_peer_id("solo");
        }
        SessionMode::Host { bind_addr, name } => {
            if let Err(err) = check_udp_port_bindable(*bind_addr) {
                error!("Failed to bind UDP host socket at {bind_addr}: {err}");
                abort_connecting_to_multiplayer(
                    format!("Unable to bind UDP port {}: {err}", bind_addr.port()),
                    &mut notice,
                    &mut toast,
                    &mut next_app_state,
                    next_menu_screen.as_deref_mut(),
                );
                return;
            }

            let world = config.build_world();
            sim.replace_world(world.clone());
            *session = NetSessionState::from_mode_with_mod_hash(
                config.mode.clone(),
                config.required_mod_set_hash,
            );
            logger.set_role(DesyncLogRole::Host);
            logger.set_peer_id(name.clone());

            reset_authoritative_server_resources(&mut commands);
            commands.insert_resource(ServerModPolicy {
                required_mod_set_hash: config.required_mod_set_hash,
            });
            commands.insert_resource(AuthoritativeSimWorld::new(world));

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
        SessionMode::Join { .. } => {
            // `RemoteUdpClient`, `LocalSimWorld`, and `NetSessionState` were already
            // initialized and snapshot-hydrated while in `AppState::Connecting`.
        }
    }
}

pub(crate) type NonClientPeerFilter = (With<lightyear::prelude::server::LinkOf>, Without<Client>);

#[derive(SystemParam)]
pub(crate) struct NetShutdownQueries<'w, 's> {
    pub clients_q: Query<'w, 's, Entity, With<Client>>,
    pub client_ofs_q: Query<'w, 's, Entity, NonClientPeerFilter>,
    pub servers_q: Query<'w, 's, Entity, With<Server>>,
    pub session: ResMut<'w, NetSessionState>,
}

pub(crate) fn shutdown_active_network_session(
    commands: &mut Commands,
    net: &mut NetShutdownQueries<'_, '_>,
) {
    for entity in &net.clients_q {
        commands.trigger(Disconnect { entity });
        commands.trigger(Unlink {
            entity,
            reason: UnlinkReason::UserRequested(None),
        });
        commands.entity(entity).try_despawn();
    }

    for entity in &net.servers_q {
        commands.trigger(Stop { entity });
    }
    for entity in &net.client_ofs_q {
        commands
            .entity(entity)
            .insert(Disconnected::default())
            .try_despawn();
    }
    for entity in &net.servers_q {
        commands.trigger(Unlink {
            entity,
            reason: UnlinkReason::ServerStopped,
        });
        commands.entity(entity).try_despawn();
    }

    teardown_authoritative_server(commands);

    let preserved_rejection = net.session.last_join_rejection.take();
    *net.session = NetSessionState::from_mode(SessionMode::Solo);
    net.session.last_join_rejection = preserved_rejection;
}

fn teardown_network_session(
    mut commands: Commands,
    mut net: NetShutdownQueries<'_, '_>,
    mut watchdog: ResMut<ConnectingWatchdog>,
) {
    watchdog.timer.pause();
    shutdown_active_network_session(&mut commands, &mut net);
}

fn tick_connecting_watchdog(
    time: Res<Time>,
    session: Res<NetSessionState>,
    mut watchdog: ResMut<ConnectingWatchdog>,
    mut notice: ResMut<ConnectionFailureNotice>,
    mut toast: ResMut<HudToast>,
    mut next_app_state: ResMut<NextState<AppState>>,
    mut next_menu_screen: Option<ResMut<NextState<MenuScreen>>>,
) {
    if session.has_snapshot || watchdog.timer.is_paused() {
        return;
    }

    watchdog.timer.tick(time.delta());
    if watchdog.timer.just_finished() {
        let target = match &session.mode {
            SessionMode::Join { server_addr, .. } => server_addr.to_string(),
            _ => "server".to_owned(),
        };
        let reason = format!(
            "Connection to {target} timed out after {:.0}s",
            CONNECTING_TIMEOUT_SECS
        );
        warn!("{reason}");
        abort_connecting_to_multiplayer(
            reason,
            &mut notice,
            &mut toast,
            &mut next_app_state,
            next_menu_screen.as_deref_mut(),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_connection_state(
    connecting_q: Query<(), (With<Client>, With<Connecting>)>,
    disconnected_q: Query<&Disconnected, With<Client>>,
    connected_q: Query<(), (With<Client>, With<Connected>)>,
    app_state: Res<State<AppState>>,
    mut next_app_state: ResMut<NextState<AppState>>,
    mut next_menu_screen: Option<ResMut<NextState<MenuScreen>>>,
    mut session: ResMut<NetSessionState>,
    mut notice: ResMut<ConnectionFailureNotice>,
    mut toast: ResMut<HudToast>,
) {
    if !connecting_q.is_empty() || !connected_q.is_empty() {
        session.saw_connecting = true;
    }

    if connected_q.is_empty()
        && connecting_q.is_empty()
        && !disconnected_q.is_empty()
        && (session.hello_sent || session.saw_connecting)
    {
        session.hello_sent = false;
        session.saw_connecting = false;
        session.has_snapshot = false;
        session.local_player_id = None;
        session.peers.clear();
        session.peer_cursors.clear();
        session.pending_batches.clear();
        session.pending_checksums.clear();
        session.last_sent_cursor = None;
        session.sync_status = SyncStatus::Connecting;
        let reason = if let Some(rejection) = &session.last_join_rejection {
            format!("Join rejected: {rejection}")
        } else if let Some(disc) = disconnected_q.iter().next() {
            format!("Disconnected: {}", disc.reason)
        } else {
            "Disconnected from server".to_owned()
        };
        if *app_state.get() == AppState::Connecting {
            abort_connecting_to_multiplayer(
                reason,
                &mut notice,
                &mut toast,
                &mut next_app_state,
                next_menu_screen.as_deref_mut(),
            );
        } else {
            toast.show(reason);
        }
    }
}

type ConnectedClientFilter = (With<Client>, With<Connected>);
type JoinRejectedReceiverItem<'w> = (Entity, &'w mut MessageReceiver<JoinRejected>);

#[allow(clippy::too_many_arguments)]
fn recv_join_rejected(
    mut commands: Commands,
    mut receivers_q: Query<JoinRejectedReceiverItem<'_>, ConnectedClientFilter>,
    app_state: Res<State<AppState>>,
    mut next_app_state: ResMut<NextState<AppState>>,
    mut next_menu_screen: Option<ResMut<NextState<MenuScreen>>>,
    mut session: ResMut<NetSessionState>,
    mut notice: ResMut<ConnectionFailureNotice>,
    mut toast: ResMut<HudToast>,
) {
    for (entity, mut receiver) in &mut receivers_q {
        for rejected in receiver.receive() {
            error!("Server rejected join: {}", rejected.reason);
            let msg = format!("Join rejected: {}", rejected.reason);
            session.last_join_rejection = Some(rejected.reason.clone());
            commands.trigger(Disconnect { entity });
            if *app_state.get() == AppState::Connecting {
                abort_connecting_to_multiplayer(
                    msg,
                    &mut notice,
                    &mut toast,
                    &mut next_app_state,
                    next_menu_screen.as_deref_mut(),
                );
            } else {
                toast.show(msg);
            }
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
    hovered: Option<Res<HoveredTile>>,
    mut senders_q: Query<&mut MessageSender<ClientCursorUpdate>, (With<Client>, With<Connected>)>,
    mut session: ResMut<NetSessionState>,
) {
    let Some(hovered) = hovered else {
        return;
    };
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

#[allow(clippy::too_many_arguments)]
fn recv_world_snapshots(
    mut receivers_q: Query<&mut MessageReceiver<WorldSnapshot>, (With<Client>, With<Connected>)>,
    mut sim: ResMut<LocalSimWorld>,
    mut session: ResMut<NetSessionState>,
    mut watchdog: ResMut<ConnectingWatchdog>,
    mut notice: ResMut<ConnectionFailureNotice>,
    mut logger: ResMut<JsonlDesyncLogger>,
    mut toast: ResMut<HudToast>,
    app_state: Res<State<AppState>>,
    mut next_app_state: ResMut<NextState<AppState>>,
    mut next_menu_screen: Option<ResMut<NextState<MenuScreen>>>,
) {
    for mut receiver in &mut receivers_q {
        for snapshot in receiver.receive() {
            match snapshot.restore_world() {
                Ok(restored) => {
                    let snap_tick = restored.tick();
                    sim.replace_world(restored);
                    session.local_player_id = Some(snapshot.assigned_player_id);
                    session.has_snapshot = true;
                    session.last_join_rejection = None;
                    notice.0 = None;
                    watchdog.timer.pause();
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
                    next_app_state.set_if_different(AppState::InGame);
                }
                Err(err) => {
                    error!("Failed to restore WorldSnapshot: {err}");
                    let actual_hash = sim.world().state_hash();
                    session.sync_status = SyncStatus::Desync {
                        tick: snapshot.tick,
                        expected_hash: snapshot.state_hash,
                        actual_hash,
                    };
                    let msg = format!("Snapshot error: {err}");
                    if *app_state.get() == AppState::Connecting {
                        abort_connecting_to_multiplayer(
                            msg,
                            &mut notice,
                            &mut toast,
                            &mut next_app_state,
                            next_menu_screen.as_deref_mut(),
                        );
                    } else {
                        toast.show(msg);
                    }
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
