// SPDX-License-Identifier: MPL-2.0
//! Automated multiplayer UDP lockstep integration tests for Chokeprice.
//!
//! Covers:
//! 1. Dedicated `server_headless` + 2 UDP clients submitting conflicting & non-conflicting
//!    commands, verifying single shared-treasury deduction, targeted `CommandRejected`,
//!    15 Hz peer cursor presence, periodic 50-tick `ChecksumReport`, identical `state_hash()`,
//!    JSONL desync log parity, and late-join `WorldSnapshot` mid-session sync (Client 3).
//! 2. Combined `HostClient` + remote UDP client lockstep parity (`--host` + `--join`).

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use lightyear::prelude::client::*;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use net_protocol::{
    AcceptedCommand, AcceptedCommandBatch, ChecksumReport, ClientCommandRequest,
    ClientCursorUpdate, ClientHello, CommandRejected, CursorUnreliableChannel, DEV_PRIVATE_KEY,
    DesyncLogRole, JoinRejected, JsonlDesyncLogger, PROTOCOL_ID, PeerCursorBatch, PeerDescriptor,
    PeerRoster, ProtocolPlugin, ReliableOrderedChannel, WorldSnapshot, command_batch_hash,
    lightyear_tick_duration,
};
use server_headless::{
    AuthoritativeServerPlugin, AuthoritativeSimWorld, ConnectedPeerRegistry, ServerModPolicy,
    load_authoritative_save_from_path, spawn_netcode_udp_server,
};
use sim_core::economy::{
    COST_CONDUIT_MILLI, COST_EXPORT_HUB_MILLI, COST_EXTRACTOR_MILLI, COST_PROCESSOR_MILLI,
    RulesetConfig, RulesetOverride,
};
use sim_core::{
    BuildingKind, CommandError, ModStamp, PlanetProfile, PlayerCommand, PlayerId, SimWorld,
    Terrain, Tick, TilePos, compute_mod_set_hash, encode_save, vanilla_mod_set_hash,
};

fn mars_profile_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/planets/mars_prototype.ron")
}

/// Locate a contiguous 4-tile factory chain site (`Extractor -> Conduit -> Processor -> ExportHub`)
/// plus one separate open regolith tile for conflict testing.
fn find_test_sites(world: &SimWorld) -> ([TilePos; 4], TilePos) {
    let terrain = world.terrain();
    let w = terrain.width();
    let h = terrain.height();

    let mut chain = None;
    'outer: for (pos, tile) in terrain.iter() {
        if tile.resource_kind().is_none() {
            continue;
        }
        for (dx, dy) in [(1i32, 0i32), (0, 1), (-1, 0), (0, -1)] {
            let mut candidate = [pos; 4];
            let mut ok = true;
            for (step, slot) in candidate.iter_mut().enumerate().skip(1) {
                let nx = pos.x as i32 + dx * step as i32;
                let ny = pos.y as i32 + dy * step as i32;
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    ok = false;
                    break;
                }
                let p = TilePos::new(nx as u32, ny as u32);
                if !terrain.get(p).is_some_and(Terrain::is_buildable) {
                    ok = false;
                    break;
                }
                *slot = p;
            }
            if ok {
                chain = Some(candidate);
                break 'outer;
            }
        }
    }
    let chain = chain.expect("mars_prototype must contain a 4-tile factory site");
    let chain_set: BTreeSet<TilePos> = chain.into_iter().collect();

    let contested = terrain
        .iter()
        .find(|(pos, tile)| tile.is_buildable() && !chain_set.contains(pos))
        .map(|(pos, _)| pos)
        .expect("mars_prototype must contain an open tile for conflict test");

    (chain, contested)
}

#[derive(Resource)]
struct TestClientState {
    name: String,
    mod_set_hash: [u8; 32],
    player_id: Option<PlayerId>,
    world: Option<SimWorld>,
    peers: Vec<PeerDescriptor>,
    peer_cursors: BTreeMap<PlayerId, TilePos>,
    rejected: Vec<CommandRejected>,
    join_rejected: Vec<JoinRejected>,
    disconnected: bool,
    checksum_results: Vec<(Tick, bool)>,
    pending_batches: BTreeMap<Tick, Vec<AcceptedCommand>>,
    pending_checksums: BTreeMap<Tick, [u8; 32]>,
    outbound_commands: Vec<(PlayerCommand, bool)>,
    outbound_cursor: Option<Option<TilePos>>,
    next_seq: u32,
    hello_sent: bool,
    log_on_client_replay: bool,
}

impl TestClientState {
    fn new(name: impl Into<String>, log_on_client_replay: bool) -> Self {
        Self::with_mod_hash(name, vanilla_mod_set_hash(), log_on_client_replay)
    }

    fn with_mod_hash(
        name: impl Into<String>,
        mod_set_hash: [u8; 32],
        log_on_client_replay: bool,
    ) -> Self {
        Self {
            name: name.into(),
            mod_set_hash,
            player_id: None,
            world: None,
            peers: Vec::new(),
            peer_cursors: BTreeMap::new(),
            rejected: Vec::new(),
            join_rejected: Vec::new(),
            disconnected: false,
            checksum_results: Vec::new(),
            pending_batches: BTreeMap::new(),
            pending_checksums: BTreeMap::new(),
            outbound_commands: Vec::new(),
            outbound_cursor: None,
            next_seq: 1,
            hello_sent: false,
            log_on_client_replay,
        }
    }
}

struct TestClientPlugin;

impl Plugin for TestClientPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PreUpdate,
            (
                client_track_disconnected,
                client_recv_join_rejected,
                client_recv_snapshot,
                client_recv_roster,
                client_recv_batches,
                client_recv_checksums,
                client_recv_rejections,
                client_recv_cursors,
            )
                .chain()
                .after(MessageSystems::Receive),
        )
        .add_systems(
            Update,
            (
                client_send_hello,
                client_flush_commands,
                client_flush_cursor,
            ),
        );
    }
}

fn client_track_disconnected(
    disconnected_q: Query<(), (With<Client>, With<Disconnected>)>,
    connected_q: Query<(), (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
) {
    if state.hello_sent && connected_q.is_empty() && !disconnected_q.is_empty() {
        state.disconnected = true;
    }
}

type ConnectedClientFilter = (With<Client>, With<Connected>);
type JoinRejectedReceiverItem<'w> = (Entity, &'w mut MessageReceiver<JoinRejected>);

fn client_recv_join_rejected(
    mut commands: Commands,
    mut q: Query<JoinRejectedReceiverItem<'_>, ConnectedClientFilter>,
    mut state: ResMut<TestClientState>,
) {
    for (entity, mut receiver) in &mut q {
        for rejected in receiver.receive() {
            state.join_rejected.push(rejected);
            commands.trigger(Disconnect { entity });
        }
    }
}

fn client_send_hello(
    mut q: Query<&mut MessageSender<ClientHello>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
) {
    if state.hello_sent {
        return;
    }
    if let Ok(mut sender) = q.single_mut() {
        sender.send::<ReliableOrderedChannel>(ClientHello {
            name: state.name.clone(),
            mod_set_hash: state.mod_set_hash,
        });
        state.hello_sent = true;
    }
}

fn client_flush_commands(
    mut q: Query<&mut MessageSender<ClientCommandRequest>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
) {
    if state.world.is_none() || state.outbound_commands.is_empty() {
        return;
    }
    let Ok(mut sender) = q.single_mut() else {
        return;
    };
    let queued = core::mem::take(&mut state.outbound_commands);
    for (command, suppress_occupied_toast) in queued {
        let client_seq = state.next_seq;
        state.next_seq = state.next_seq.saturating_add(1);
        sender.send::<ReliableOrderedChannel>(ClientCommandRequest {
            client_seq,
            command,
            suppress_occupied_toast,
        });
    }
}

fn client_flush_cursor(
    mut q: Query<&mut MessageSender<ClientCursorUpdate>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
) {
    let Some(tile) = state.outbound_cursor else {
        return;
    };
    if state.world.is_none() {
        return;
    }
    if let Ok(mut sender) = q.single_mut() {
        sender.send::<CursorUnreliableChannel>(ClientCursorUpdate { tile });
        state.outbound_cursor = None;
    }
}

fn client_recv_snapshot(
    mut q: Query<&mut MessageReceiver<WorldSnapshot>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
    mut logger: ResMut<JsonlDesyncLogger>,
) {
    for mut receiver in &mut q {
        for snap in receiver.receive() {
            let restored = snap.restore_world().expect("valid snapshot");
            let snap_tick = restored.tick();
            state.player_id = Some(snap.assigned_player_id);
            state.world = Some(restored);
            state.pending_batches.retain(|&t, _| t >= snap_tick);
            state.pending_checksums.retain(|&t, _| t >= snap_tick);
            if state.log_on_client_replay {
                logger.set_peer_id(format!("P{}", snap.assigned_player_id.0));
            }
            replay_test_client(&mut state, &logger);
        }
    }
}

fn client_recv_roster(
    mut q: Query<&mut MessageReceiver<PeerRoster>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
) {
    for mut receiver in &mut q {
        for roster in receiver.receive() {
            state.peers = roster.peers;
        }
    }
}

fn client_recv_batches(
    mut q: Query<&mut MessageReceiver<AcceptedCommandBatch>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
    logger: ResMut<JsonlDesyncLogger>,
) {
    let mut got_any = false;
    for mut receiver in &mut q {
        for batch in receiver.receive() {
            let min_tick = state.world.as_ref().map_or(Tick(0), SimWorld::tick);
            if batch.tick >= min_tick {
                state.pending_batches.insert(batch.tick, batch.commands);
                got_any = true;
            }
        }
    }
    if got_any && state.world.is_some() {
        replay_test_client(&mut state, &logger);
    }
}

fn client_recv_checksums(
    mut q: Query<&mut MessageReceiver<ChecksumReport>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
) {
    let mut got_any = false;
    for mut receiver in &mut q {
        for report in receiver.receive() {
            let min_tick = state.world.as_ref().map_or(Tick(0), SimWorld::tick);
            if report.tick >= min_tick {
                state
                    .pending_checksums
                    .insert(report.tick, report.state_hash);
                got_any = true;
            }
        }
    }
    if got_any {
        verify_test_client_checksum(&mut state);
    }
}

fn client_recv_rejections(
    mut q: Query<&mut MessageReceiver<CommandRejected>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
) {
    for mut receiver in &mut q {
        for rejected in receiver.receive() {
            state.rejected.push(rejected);
        }
    }
}

fn client_recv_cursors(
    mut q: Query<&mut MessageReceiver<PeerCursorBatch>, (With<Client>, With<Connected>)>,
    mut state: ResMut<TestClientState>,
) {
    for mut receiver in &mut q {
        for batch in receiver.receive() {
            for cursor in batch.cursors {
                if Some(cursor.player_id) == state.player_id {
                    continue;
                }
                match cursor.tile {
                    Some(pos) => {
                        state.peer_cursors.insert(cursor.player_id, pos);
                    }
                    None => {
                        state.peer_cursors.remove(&cursor.player_id);
                    }
                }
            }
        }
    }
}

fn replay_test_client(state: &mut TestClientState, logger: &JsonlDesyncLogger) {
    verify_test_client_checksum(state);

    while let Some(current_tick) = state.world.as_ref().map(SimWorld::tick) {
        let Some(commands) = state.pending_batches.remove(&current_tick) else {
            break;
        };
        let world = state.world.as_mut().expect("world checked above");
        for cmd in &commands {
            world
                .apply_command(current_tick, cmd.player_id, cmd.command)
                .expect("authoritative accepted command must apply on client");
        }
        world.step();

        if state.log_on_client_replay {
            let next_tick = world.tick();
            let cmd_hash = command_batch_hash(current_tick, &commands);
            let state_hash = world.state_hash();
            logger.record(u64::from(next_tick.0), cmd_hash, state_hash);
        }

        verify_test_client_checksum(state);
    }
}

fn verify_test_client_checksum(state: &mut TestClientState) {
    let Some(world) = state.world.as_ref() else {
        return;
    };
    let tick = world.tick();
    if let Some(expected_hash) = state.pending_checksums.remove(&tick) {
        let matches = world.state_hash() == expected_hash;
        state.checksum_results.push((tick, matches));
    }
}

fn spawn_headless_server_app(profile: PlanetProfile, jsonl_path: Option<PathBuf>) -> App {
    let mut app = App::new();
    let logger = match jsonl_path {
        Some(path) => JsonlDesyncLogger::to_file(DesyncLogRole::HeadlessServer, "server", path)
            .expect("create server jsonl log"),
        None => JsonlDesyncLogger::disabled(DesyncLogRole::HeadlessServer, "server"),
    };
    app.add_plugins((
        MinimalPlugins,
        ServerPlugins {
            tick_duration: lightyear_tick_duration(),
        },
        ProtocolPlugin,
        AuthoritativeServerPlugin,
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        20,
    )))
    .insert_resource(AuthoritativeSimWorld::new(SimWorld::new(profile)))
    .insert_resource(logger)
    .add_systems(Startup, |mut commands: Commands| {
        let bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        spawn_netcode_udp_server(&mut commands, bind_addr);
    });
    app.finish();
    app.cleanup();
    app.update();
    app
}

fn server_bound_addr(server_app: &mut App) -> SocketAddr {
    let mut q = server_app
        .world_mut()
        .query_filtered::<&LocalAddr, With<Server>>();
    q.single(server_app.world())
        .expect("server entity must have LocalAddr")
        .0
}

fn spawn_headless_udp_client_app(
    server_addr: SocketAddr,
    client_id: u64,
    name: &str,
    jsonl_path: Option<PathBuf>,
) -> App {
    spawn_headless_udp_client_app_with_mods(
        server_addr,
        client_id,
        name,
        vanilla_mod_set_hash(),
        jsonl_path,
    )
}

fn spawn_headless_udp_client_app_with_mods(
    server_addr: SocketAddr,
    client_id: u64,
    name: &str,
    mod_set_hash: [u8; 32],
    jsonl_path: Option<PathBuf>,
) -> App {
    let mut app = App::new();
    let logger = match jsonl_path {
        Some(path) => JsonlDesyncLogger::to_file(DesyncLogRole::Client, name, path)
            .expect("create client jsonl log"),
        None => JsonlDesyncLogger::disabled(DesyncLogRole::Client, name),
    };
    app.add_plugins((
        MinimalPlugins,
        ClientPlugins {
            tick_duration: lightyear_tick_duration(),
        },
        ProtocolPlugin,
        TestClientPlugin,
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        20,
    )))
    .insert_resource(TestClientState::with_mod_hash(name, mod_set_hash, true))
    .insert_resource(logger)
    .add_systems(Startup, move |mut commands: Commands| {
        let auth = Authentication::Manual {
            server_addr,
            client_id,
            private_key: DEV_PRIVATE_KEY,
            protocol_id: PROTOCOL_ID,
        };
        let netcode_client =
            NetcodeClient::new(auth, lightyear::prelude::client::NetcodeConfig::default())
                .expect("valid test NetcodeClient");
        let entity = commands
            .spawn((
                Client,
                LocalAddr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
                PeerAddr(server_addr),
                Link::default(),
                netcode_client,
                UdpIo::default(),
            ))
            .id();
        commands.trigger(Connect { entity });
    });
    app.finish();
    app.cleanup();
    app.update();
    app
}

fn step_apps(apps: &mut [&mut App], iterations: usize) {
    for _ in 0..iterations {
        for app in apps.iter_mut() {
            app.update();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_until(apps: &mut [&mut App], timeout: Duration, mut pred: impl FnMut(&[&App]) -> bool) {
    let start = Instant::now();
    loop {
        {
            let views: Vec<&App> = apps.iter().map(|a| &**a).collect();
            if pred(&views) {
                return;
            }
        }
        assert!(
            start.elapsed() < timeout,
            "timed out waiting for multiplayer condition after {:?}",
            timeout
        );
        step_apps(apps, 1);
    }
}

#[test]
fn two_udp_clients_and_late_joiner_maintain_lockstep_and_handle_conflicts() {
    let profile = PlanetProfile::load_from_path(mars_profile_path()).expect("load mars_prototype");
    let baseline = SimWorld::new(profile.clone());
    let (site, contested_pos) = find_test_sites(&baseline);

    let log_dir = std::env::temp_dir().join(format!("chokeprice_coop_test_{}", std::process::id()));
    let server_jsonl = log_dir.join("server.jsonl");
    let c1_jsonl = log_dir.join("c1.jsonl");

    let mut server = spawn_headless_server_app(profile, Some(server_jsonl.clone()));
    let server_addr = server_bound_addr(&mut server);
    assert_ne!(server_addr.port(), 0);

    let mut c1 = spawn_headless_udp_client_app(server_addr, 101, "P1", Some(c1_jsonl.clone()));
    {
        let mut apps = [&mut server, &mut c1];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let s1 = views[1].world().resource::<TestClientState>();
            s1.world.is_some() && s1.peers.len() == 1
        });
    }

    let mut c2 = spawn_headless_udp_client_app(server_addr, 202, "P2", None);

    // 1. Wait until both clients receive WorldSnapshot and 2-peer PeerRoster.
    {
        let mut apps = [&mut server, &mut c1, &mut c2];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let s1 = views[1].world().resource::<TestClientState>();
            let s2 = views[2].world().resource::<TestClientState>();
            s1.world.is_some() && s2.world.is_some() && s1.peers.len() == 2 && s2.peers.len() == 2
        });
    }

    let p1_id = c1
        .world()
        .resource::<TestClientState>()
        .player_id
        .expect("P1 player_id");
    let p2_id = c2
        .world()
        .resource::<TestClientState>()
        .player_id
        .expect("P2 player_id");
    assert_eq!(p1_id, PlayerId(1));
    assert_eq!(p2_id, PlayerId(2));

    // 2. Verify 15 Hz unreliable peer cursor replication across both clients.
    c1.world_mut()
        .resource_mut::<TestClientState>()
        .outbound_cursor = Some(Some(site[0]));
    c2.world_mut()
        .resource_mut::<TestClientState>()
        .outbound_cursor = Some(Some(site[1]));

    {
        let mut apps = [&mut server, &mut c1, &mut c2];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let s1 = views[1].world().resource::<TestClientState>();
            let s2 = views[2].world().resource::<TestClientState>();
            s1.peer_cursors.get(&p2_id) == Some(&site[1])
                && s2.peer_cursors.get(&p1_id) == Some(&site[0])
        });
    }

    // Align to the start of a fresh 100ms FixedUpdate window so both clients' UDP packets
    // arrive at the server inside the exact same tick before `step_authoritative_sim` runs.
    let start_tick = server
        .world()
        .resource::<AuthoritativeSimWorld>()
        .world()
        .tick();
    {
        let mut apps = [&mut server, &mut c1, &mut c2];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            views[0]
                .world()
                .resource::<AuthoritativeSimWorld>()
                .world()
                .tick()
                > start_tick
        });
    }

    // 3. Submit conflicting + non-conflicting co-op commands in the same tick window.
    //    - Both P1 and P2 target `contested_pos`; deterministic (PlayerId, seq) ordering
    //      accepts P1 (Conduit) and sends targeted CommandRejected(TileOccupied) to P2.
    //    - Together P1 + P2 build a complete Extractor -> Conduit -> Processor -> ExportHub chain.
    {
        let mut s1 = c1.world_mut().resource_mut::<TestClientState>();
        s1.outbound_commands.push((
            PlayerCommand::PlaceBuilding {
                pos: contested_pos,
                kind: BuildingKind::Conduit,
            },
            false,
        ));
        s1.outbound_commands.push((
            PlayerCommand::PlaceBuilding {
                pos: site[0],
                kind: BuildingKind::Extractor,
            },
            false,
        ));
        s1.outbound_commands.push((
            PlayerCommand::PlaceBuilding {
                pos: site[1],
                kind: BuildingKind::Conduit,
            },
            false,
        ));
    }
    {
        let mut s2 = c2.world_mut().resource_mut::<TestClientState>();
        s2.outbound_commands.push((
            PlayerCommand::PlaceBuilding {
                pos: contested_pos,
                kind: BuildingKind::Processor,
            },
            false,
        ));
        s2.outbound_commands.push((
            PlayerCommand::PlaceBuilding {
                pos: site[2],
                kind: BuildingKind::Processor,
            },
            false,
        ));
        s2.outbound_commands.push((
            PlayerCommand::PlaceBuilding {
                pos: site[3],
                kind: BuildingKind::ExportHub,
            },
            false,
        ));
    }
    // Flush both clients' UDP sends before stepping the server.
    c1.update();
    c2.update();
    std::thread::sleep(Duration::from_millis(5));

    // Step past tick 50 so ChecksumReport is emitted and verified by both clients.
    {
        let mut apps = [&mut server, &mut c1, &mut c2];
        wait_until(&mut apps, Duration::from_secs(8), |views| {
            let sw = views[0].world().resource::<AuthoritativeSimWorld>().world();
            let s1 = views[1].world().resource::<TestClientState>();
            let s2 = views[2].world().resource::<TestClientState>();
            sw.tick().0 >= 60
                && s1.world.as_ref().is_some_and(|w| w.tick() == sw.tick())
                && s2.world.as_ref().is_some_and(|w| w.tick() == sw.tick())
                && !s1.checksum_results.is_empty()
                && !s2.checksum_results.is_empty()
        });
    }

    let server_world = server.world().resource::<AuthoritativeSimWorld>().world();
    let c1_state = c1.world().resource::<TestClientState>();
    let c2_state = c2.world().resource::<TestClientState>();
    let c1_world = c1_state.world.as_ref().expect("C1 world");
    let c2_world = c2_state.world.as_ref().expect("C2 world");

    // Verify conflict resolution & targeted rejection toast.
    assert!(c1_state.rejected.is_empty(), "P1 must not be rejected");
    assert_eq!(c2_state.rejected.len(), 1);
    assert_eq!(
        c2_state.rejected[0].error,
        CommandError::TileOccupied { pos: contested_pos }
    );

    // Contested tile belongs to P1 as Conduit, never P2's Processor.
    let contested_building = server_world
        .building_at(contested_pos)
        .expect("contested building placed");
    assert_eq!(contested_building.kind, BuildingKind::Conduit);
    assert_eq!(contested_building.placed_by, p1_id);

    // Shared treasury deducted contested tile exactly once + 4-building chain cost.
    let expected_spent = COST_EXTRACTOR_MILLI
        + 2 * COST_CONDUIT_MILLI
        + COST_PROCESSOR_MILLI
        + COST_EXPORT_HUB_MILLI;
    assert_eq!(server_world.treasury().lifetime_spent_milli, expected_spent);
    assert!(
        server_world.treasury().lifetime_revenue_milli > 0,
        "shared co-op chain must export alloy and generate revenue"
    );

    // All 50-tick ChecksumReports passed and state hashes are bit-identical.
    assert!(c1_state.checksum_results.iter().all(|(_, ok)| *ok));
    assert!(c2_state.checksum_results.iter().all(|(_, ok)| *ok));
    assert_eq!(server_world.state_hash(), c1_world.state_hash());
    assert_eq!(server_world.state_hash(), c2_world.state_hash());

    // 4. Late-join sync: Client 3 connects mid-session and receives WorldSnapshot at tick >= 60.
    let mut c3 = spawn_headless_udp_client_app(server_addr, 303, "P3", None);
    {
        let mut apps = [&mut server, &mut c1, &mut c2, &mut c3];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let s3 = views[3].world().resource::<TestClientState>();
            s3.world.is_some() && s3.peers.len() == 3
        });
    }

    // Late joiner submits DemolishBuilding on contested_pos, then advance 15 more ticks.
    c3.world_mut()
        .resource_mut::<TestClientState>()
        .outbound_commands
        .push((
            PlayerCommand::DemolishBuilding { pos: contested_pos },
            false,
        ));
    let target_tick = server
        .world()
        .resource::<AuthoritativeSimWorld>()
        .world()
        .tick()
        .0
        + 15;

    {
        let mut apps = [&mut server, &mut c1, &mut c2, &mut c3];
        wait_until(&mut apps, Duration::from_secs(6), |views| {
            let sw = views[0].world().resource::<AuthoritativeSimWorld>().world();
            sw.tick().0 >= target_tick
                && views[1..=3].iter().all(|v| {
                    v.world()
                        .resource::<TestClientState>()
                        .world
                        .as_ref()
                        .is_some_and(|w| w.tick() == sw.tick())
                })
        });
    }

    let sw = server.world().resource::<AuthoritativeSimWorld>().world();
    let w1 = c1
        .world()
        .resource::<TestClientState>()
        .world
        .as_ref()
        .expect("C1 world");
    let w2 = c2
        .world()
        .resource::<TestClientState>()
        .world
        .as_ref()
        .expect("C2 world");
    let w3 = c3
        .world()
        .resource::<TestClientState>()
        .world
        .as_ref()
        .expect("C3 world");

    assert!(sw.building_at(contested_pos).is_none());
    assert_eq!(sw.state_hash(), w1.state_hash());
    assert_eq!(sw.state_hash(), w2.state_hash());
    assert_eq!(sw.state_hash(), w3.state_hash());

    // Verify JSONL desync logs match across server and C1 at tick 50.
    let server_lines = std::fs::read_to_string(&server_jsonl).expect("read server jsonl");
    let c1_lines = std::fs::read_to_string(&c1_jsonl).expect("read c1 jsonl");
    let find_tick_hash = |raw: &str, target: u64| -> Option<String> {
        raw.lines().find_map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).ok()?;
            if v["tick"] == target {
                v["state_hash"].as_str().map(str::to_owned)
            } else {
                None
            }
        })
    };
    let server_h50 = find_tick_hash(&server_lines, 50).expect("server tick 50 jsonl");
    let c1_h50 = find_tick_hash(&c1_lines, 50).expect("c1 tick 50 jsonl");
    assert_eq!(server_h50, c1_h50);

    let _ = std::fs::remove_dir_all(&log_dir);
}

#[test]
fn host_client_and_remote_udp_client_maintain_lockstep() {
    let profile = PlanetProfile::load_from_path(mars_profile_path()).expect("load mars_prototype");
    let baseline = SimWorld::new(profile.clone());
    let (site, _) = find_test_sites(&baseline);

    let mut host = App::new();
    host.add_plugins((
        MinimalPlugins,
        ServerPlugins {
            tick_duration: lightyear_tick_duration(),
        },
        ClientPlugins {
            tick_duration: lightyear_tick_duration(),
        },
        ProtocolPlugin,
        AuthoritativeServerPlugin,
        TestClientPlugin,
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        20,
    )))
    .insert_resource(AuthoritativeSimWorld::new(SimWorld::new(profile)))
    .insert_resource(TestClientState::new("P1", false))
    .insert_resource(JsonlDesyncLogger::disabled(DesyncLogRole::Host, "P1"))
    .add_systems(Startup, |mut commands: Commands| {
        let bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let server_entity = spawn_netcode_udp_server(&mut commands, bind_addr);
        let host_client = commands
            .spawn((
                Client,
                LinkOf {
                    endpoint: server_entity,
                },
                Linked,
            ))
            .id();
        commands.trigger(Connect {
            entity: host_client,
        });
    });
    host.finish();
    host.cleanup();
    host.update();

    let server_addr = server_bound_addr(&mut host);
    let mut remote = spawn_headless_udp_client_app(server_addr, 404, "P2", None);

    {
        let mut apps = [&mut host, &mut remote];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let sh = views[0].world().resource::<TestClientState>();
            let sr = views[1].world().resource::<TestClientState>();
            sh.world.is_some() && sr.world.is_some() && sh.peers.len() == 2 && sr.peers.len() == 2
        });
    }

    host.world_mut()
        .resource_mut::<TestClientState>()
        .outbound_commands
        .push((
            PlayerCommand::PlaceBuilding {
                pos: site[0],
                kind: BuildingKind::Extractor,
            },
            false,
        ));
    remote
        .world_mut()
        .resource_mut::<TestClientState>()
        .outbound_commands
        .push((
            PlayerCommand::PlaceBuilding {
                pos: site[1],
                kind: BuildingKind::Conduit,
            },
            false,
        ));

    {
        let mut apps = [&mut host, &mut remote];
        wait_until(&mut apps, Duration::from_secs(6), |views| {
            let auth = views[0].world().resource::<AuthoritativeSimWorld>().world();
            let sh = views[0].world().resource::<TestClientState>();
            let sr = views[1].world().resource::<TestClientState>();
            auth.tick().0 >= 55
                && sh.world.as_ref().is_some_and(|w| w.tick() == auth.tick())
                && sr.world.as_ref().is_some_and(|w| w.tick() == auth.tick())
                && !sh.checksum_results.is_empty()
                && !sr.checksum_results.is_empty()
        });
    }

    let auth = host.world().resource::<AuthoritativeSimWorld>().world();
    let sh = host.world().resource::<TestClientState>();
    let sr = remote.world().resource::<TestClientState>();
    assert!(sh.checksum_results.iter().all(|(_, ok)| *ok));
    assert!(sr.checksum_results.iter().all(|(_, ok)| *ok));
    assert_eq!(
        auth.state_hash(),
        sh.world.as_ref().expect("host local").state_hash()
    );
    assert_eq!(
        auth.state_hash(),
        sr.world.as_ref().expect("remote").state_hash()
    );
}

#[test]
fn mismatched_mod_set_hash_client_receives_join_rejected_without_snapshot() {
    let profile = PlanetProfile::load_from_path(mars_profile_path()).expect("load mars_prototype");
    let mut server = spawn_headless_server_app(profile, None);
    let server_addr = server_bound_addr(&mut server);

    let mut c_good = spawn_headless_udp_client_app(server_addr, 701, "GoodPeer", None);
    let mut c_bad =
        spawn_headless_udp_client_app_with_mods(server_addr, 702, "BadModPeer", [0xAB; 32], None);

    {
        let mut apps = [&mut server, &mut c_good, &mut c_bad];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let s_good = views[1].world().resource::<TestClientState>();
            let s_bad = views[2].world().resource::<TestClientState>();
            s_good.world.is_some()
                && s_good.peers.len() == 1
                && !s_bad.join_rejected.is_empty()
                && s_bad.disconnected
        });
    }

    let s_bad = c_bad.world().resource::<TestClientState>();
    assert_eq!(s_bad.join_rejected.len(), 1);
    assert!(
        s_bad.join_rejected[0].reason.contains("Mod set mismatch"),
        "unexpected rejection reason: {}",
        s_bad.join_rejected[0].reason
    );
    assert!(s_bad.world.is_none());
    assert!(s_bad.player_id.is_none());
    assert!(s_bad.peers.is_empty());

    let registry = server.world().resource::<ConnectedPeerRegistry>();
    assert_eq!(registry.len(), 1);

    // Advance enough ticks for server eviction grace timer to clean up any remaining ClientOf.
    let target_tick = server
        .world()
        .resource::<AuthoritativeSimWorld>()
        .world()
        .tick()
        .0
        + 10;
    {
        let mut apps = [&mut server, &mut c_good];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let sw = views[0].world().resource::<AuthoritativeSimWorld>().world();
            let s_good = views[1].world().resource::<TestClientState>();
            sw.tick().0 >= target_tick
                && s_good.world.as_ref().is_some_and(|w| w.tick() == sw.tick())
        });
    }

    let mut active_clients = server
        .world_mut()
        .query_filtered::<Entity, (With<ClientOf>, With<Connected>)>();
    assert_eq!(active_clients.iter(server.world()).count(), 1);
}

fn build_saved_coop_cpsave(label: &str) -> (PathBuf, PathBuf, [u8; 32], TilePos, Tick) {
    let profile = PlanetProfile::load_from_path(mars_profile_path()).expect("load mars_prototype");
    let mut world = SimWorld::new(profile);
    let (site, extra_tile) = find_test_sites(&world);

    for (pos, kind) in [
        (site[0], BuildingKind::Extractor),
        (site[1], BuildingKind::Conduit),
        (site[2], BuildingKind::Processor),
        (site[3], BuildingKind::ExportHub),
    ] {
        let tick = world.tick();
        world
            .apply_command(
                tick,
                PlayerId(1),
                PlayerCommand::PlaceBuilding { pos, kind },
            )
            .expect("place pre-save factory chain");
        world.step();
    }
    for _ in 0..31 {
        world.step();
    }

    let saved_tick = world.tick();
    let expected_pre_hash = world.state_hash();
    let bytes =
        encode_save(&world, "Saved Co-op Colony", 1_700_000_555, &[]).expect("encode coop .cpsave");

    let dir = std::env::temp_dir().join(format!("chokeprice_coop_{label}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let save_path = dir.join("coop_saved.cpsave");
    std::fs::write(&save_path, bytes).expect("write coop_saved.cpsave");

    (dir, save_path, expected_pre_hash, extra_tile, saved_tick)
}

#[test]
fn headless_server_loaded_from_cpsave_syncs_joining_peers_to_identical_state_hash() {
    let (temp_dir, save_path, expected_pre_hash, extra_tile, saved_tick) =
        build_saved_coop_cpsave("headless_save");
    let (_header, auth_world, mod_policy) =
        load_authoritative_save_from_path(&save_path, &[]).expect("load authoritative save");
    assert_eq!(auth_world.world().state_hash(), expected_pre_hash);
    assert_eq!(auth_world.world().tick(), saved_tick);

    let mut server = App::new();
    server
        .add_plugins((
            MinimalPlugins,
            ServerPlugins {
                tick_duration: lightyear_tick_duration(),
            },
            ProtocolPlugin,
            AuthoritativeServerPlugin,
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            20,
        )))
        .insert_resource(auth_world)
        .insert_resource(mod_policy)
        .insert_resource(JsonlDesyncLogger::disabled(
            DesyncLogRole::HeadlessServer,
            "server",
        ))
        .add_systems(Startup, |mut commands: Commands| {
            spawn_netcode_udp_server(&mut commands, SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
        });
    server.finish();
    server.cleanup();
    server.update();

    let server_addr = server_bound_addr(&mut server);
    let mut client = spawn_headless_udp_client_app(server_addr, 801, "SaveJoiner", None);

    {
        let mut apps = [&mut server, &mut client];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let s = views[1].world().resource::<TestClientState>();
            s.world.is_some() && s.peers.len() == 1
        });
    }

    client
        .world_mut()
        .resource_mut::<TestClientState>()
        .outbound_commands
        .push((
            PlayerCommand::PlaceBuilding {
                pos: extra_tile,
                kind: BuildingKind::Conduit,
            },
            false,
        ));

    {
        let mut apps = [&mut server, &mut client];
        wait_until(&mut apps, Duration::from_secs(6), |views| {
            let sw = views[0].world().resource::<AuthoritativeSimWorld>().world();
            let cs = views[1].world().resource::<TestClientState>();
            sw.tick().0 >= 55
                && cs.world.as_ref().is_some_and(|w| w.tick() == sw.tick())
                && !cs.checksum_results.is_empty()
        });
    }

    let sw = server.world().resource::<AuthoritativeSimWorld>().world();
    let cs = client.world().resource::<TestClientState>();
    let cw = cs.world.as_ref().expect("client world");
    assert!(sw.building_at(extra_tile).is_some());
    assert_eq!(sw.buildings().len(), 5);
    assert!(cs.checksum_results.iter().all(|(_, ok)| *ok));
    assert_eq!(sw.state_hash(), cw.state_hash());

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn host_client_loaded_from_cpsave_syncs_remote_udp_peer_to_identical_state_hash() {
    let (temp_dir, save_path, expected_pre_hash, extra_tile, saved_tick) =
        build_saved_coop_cpsave("host_save");
    let (_header, auth_world, mod_policy) =
        load_authoritative_save_from_path(&save_path, &[]).expect("load authoritative save");
    assert_eq!(auth_world.world().state_hash(), expected_pre_hash);
    assert_eq!(auth_world.world().tick(), saved_tick);

    let mut host = App::new();
    host.add_plugins((
        MinimalPlugins,
        ServerPlugins {
            tick_duration: lightyear_tick_duration(),
        },
        ClientPlugins {
            tick_duration: lightyear_tick_duration(),
        },
        ProtocolPlugin,
        AuthoritativeServerPlugin,
        TestClientPlugin,
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        20,
    )))
    .insert_resource(auth_world)
    .insert_resource(mod_policy)
    .insert_resource(TestClientState::new("HostSaveP1", false))
    .insert_resource(JsonlDesyncLogger::disabled(
        DesyncLogRole::Host,
        "HostSaveP1",
    ))
    .add_systems(Startup, |mut commands: Commands| {
        let server_entity =
            spawn_netcode_udp_server(&mut commands, SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
        let host_client = commands
            .spawn((
                Client,
                LinkOf {
                    endpoint: server_entity,
                },
                Linked,
            ))
            .id();
        commands.trigger(Connect {
            entity: host_client,
        });
    });
    host.finish();
    host.cleanup();
    host.update();

    let server_addr = server_bound_addr(&mut host);
    let mut remote = spawn_headless_udp_client_app(server_addr, 802, "RemoteSaveP2", None);

    {
        let mut apps = [&mut host, &mut remote];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let sh = views[0].world().resource::<TestClientState>();
            let sr = views[1].world().resource::<TestClientState>();
            sh.world.is_some() && sr.world.is_some() && sh.peers.len() == 2 && sr.peers.len() == 2
        });
    }

    remote
        .world_mut()
        .resource_mut::<TestClientState>()
        .outbound_commands
        .push((
            PlayerCommand::PlaceBuilding {
                pos: extra_tile,
                kind: BuildingKind::Conduit,
            },
            false,
        ));

    {
        let mut apps = [&mut host, &mut remote];
        wait_until(&mut apps, Duration::from_secs(6), |views| {
            let auth = views[0].world().resource::<AuthoritativeSimWorld>().world();
            let sh = views[0].world().resource::<TestClientState>();
            let sr = views[1].world().resource::<TestClientState>();
            auth.tick().0 >= 55
                && sh.world.as_ref().is_some_and(|w| w.tick() == auth.tick())
                && sr.world.as_ref().is_some_and(|w| w.tick() == auth.tick())
                && !sh.checksum_results.is_empty()
                && !sr.checksum_results.is_empty()
        });
    }

    let auth = host.world().resource::<AuthoritativeSimWorld>().world();
    let sh = host.world().resource::<TestClientState>();
    let sr = remote.world().resource::<TestClientState>();
    assert_eq!(auth.buildings().len(), 5);
    assert!(sh.checksum_results.iter().all(|(_, ok)| *ok));
    assert!(sr.checksum_results.iter().all(|(_, ok)| *ok));
    assert_eq!(
        auth.state_hash(),
        sh.world.as_ref().expect("host world").state_hash()
    );
    assert_eq!(
        auth.state_hash(),
        sr.world.as_ref().expect("remote world").state_hash()
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn matching_non_vanilla_mod_set_hash_connects_and_syncs_with_custom_ruleset() {
    let profile = PlanetProfile::load_from_path(mars_profile_path()).expect("load mars_prototype");
    let mut ruleset = RulesetConfig::vanilla();
    let patch =
        RulesetOverride::from_ron_str("(cost_conduit_milli: 2_000, alloy_price_milli: 25_000)")
            .expect("override parses");
    ruleset.apply_override(&patch).expect("valid override");

    let custom_world = SimWorld::with_ruleset(profile, ruleset);
    let (_site, open_tile) = find_test_sites(&custom_world);
    let starting_credits = custom_world.treasury().credits_milli;

    let mod_stamp = ModStamp {
        id: "fast_logistics".to_owned(),
        version: "1.0.0".to_owned(),
        content_hash: *blake3::hash(b"fast_logistics_v1").as_bytes(),
    };
    let mod_hash = compute_mod_set_hash(&[mod_stamp]);

    let mut server = App::new();
    server
        .add_plugins((
            MinimalPlugins,
            ServerPlugins {
                tick_duration: lightyear_tick_duration(),
            },
            ProtocolPlugin,
            AuthoritativeServerPlugin,
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            20,
        )))
        .insert_resource(AuthoritativeSimWorld::new(custom_world))
        .insert_resource(ServerModPolicy {
            required_mod_set_hash: mod_hash,
        })
        .insert_resource(JsonlDesyncLogger::disabled(
            DesyncLogRole::HeadlessServer,
            "server",
        ))
        .add_systems(Startup, |mut commands: Commands| {
            spawn_netcode_udp_server(&mut commands, SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
        });
    server.finish();
    server.cleanup();
    server.update();

    let server_addr = server_bound_addr(&mut server);
    let mut c_match =
        spawn_headless_udp_client_app_with_mods(server_addr, 901, "ModdedPeer", mod_hash, None);
    let mut c_mismatch = spawn_headless_udp_client_app(server_addr, 902, "VanillaPeer", None);

    {
        let mut apps = [&mut server, &mut c_match, &mut c_mismatch];
        wait_until(&mut apps, Duration::from_secs(5), |views| {
            let s_match = views[1].world().resource::<TestClientState>();
            let s_mismatch = views[2].world().resource::<TestClientState>();
            s_match.world.is_some()
                && s_match.peers.len() == 1
                && !s_mismatch.join_rejected.is_empty()
                && s_mismatch.disconnected
        });
    }

    let s_mismatch = c_mismatch.world().resource::<TestClientState>();
    assert!(s_mismatch.world.is_none());
    assert!(
        s_mismatch.join_rejected[0]
            .reason
            .contains("Mod set mismatch")
    );

    c_match
        .world_mut()
        .resource_mut::<TestClientState>()
        .outbound_commands
        .push((
            PlayerCommand::PlaceBuilding {
                pos: open_tile,
                kind: BuildingKind::Conduit,
            },
            false,
        ));

    {
        let mut apps = [&mut server, &mut c_match];
        wait_until(&mut apps, Duration::from_secs(6), |views| {
            let sw = views[0].world().resource::<AuthoritativeSimWorld>().world();
            let cs = views[1].world().resource::<TestClientState>();
            sw.tick().0 >= 55
                && cs.world.as_ref().is_some_and(|w| w.tick() == sw.tick())
                && !cs.checksum_results.is_empty()
        });
    }

    let sw = server.world().resource::<AuthoritativeSimWorld>().world();
    let cs = c_match.world().resource::<TestClientState>();
    let cw = cs.world.as_ref().expect("matching client world");
    assert!(sw.building_at(open_tile).is_some());
    assert_eq!(sw.treasury().credits_milli, starting_credits - 2_000);
    assert!(cs.checksum_results.iter().all(|(_, ok)| *ok));
    assert_eq!(sw.state_hash(), cw.state_hash());
}
