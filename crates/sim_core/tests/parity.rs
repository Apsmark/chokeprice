// SPDX-License-Identifier: MPL-2.0
//! 1,000-tick dual-world determinism parity integration test.

use std::collections::BTreeSet;
use std::path::PathBuf;

use sim_core::{
    BuildingKind, PlanetProfile, PlayerCommand, PlayerId, SimWorld, Terrain, Tick, TilePos,
};

fn mars_profile_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/planets/mars_prototype.ron")
}

/// Find a contiguous buildable chain starting at an ore deposit (`IronSeam` or `SiliconVein`)
/// followed by 3 buildable tiles for Conduit -> Processor -> ExportHub, avoiding `reserved`.
fn find_chain_site(world: &SimWorld, reserved: &BTreeSet<TilePos>) -> Option<[TilePos; 4]> {
    let terrain = world.terrain();
    let w = terrain.width();
    let h = terrain.height();

    for (pos, tile) in terrain.iter() {
        if tile.resource_kind().is_none() || reserved.contains(&pos) {
            continue;
        }
        // Try horizontal (+x) or vertical (+y) 4-tile footprint.
        for (dx, dy) in [(1i32, 0i32), (0, 1), (-1, 0), (0, -1)] {
            let mut chain = [pos; 4];
            let mut ok = true;
            for (step, slot) in chain.iter_mut().enumerate().skip(1) {
                let nx = pos.x as i32 + dx * step as i32;
                let ny = pos.y as i32 + dy * step as i32;
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    ok = false;
                    break;
                }
                let candidate = TilePos::new(nx as u32, ny as u32);
                let buildable = terrain.get(candidate).is_some_and(Terrain::is_buildable);
                if !buildable || reserved.contains(&candidate) {
                    ok = false;
                    break;
                }
                *slot = candidate;
            }
            if ok {
                return Some(chain);
            }
        }
    }
    None
}

/// Build an exact scripted sequence of 60 interleaved player commands across ticks 0..1000.
fn build_scripted_60_commands(world: &SimWorld) -> Vec<(Tick, PlayerId, PlayerCommand)> {
    let mut reserved = BTreeSet::new();
    let mut script: Vec<(Tick, PlayerId, PlayerCommand)> = Vec::with_capacity(60);

    // Locate 3 distinct factory chain sites (Extractor -> Conduit -> Processor -> ExportHub).
    let mut chains = Vec::new();
    for _ in 0..3 {
        let chain = find_chain_site(world, &reserved)
            .expect("mars_prototype map must have at least 3 buildable factory chain sites");
        for pos in chain {
            reserved.insert(pos);
        }
        chains.push(chain);
    }

    // Collect open regolith tiles for extra conduits / demolish cycles and one basalt tile for error testing.
    let mut regolith_tiles = Vec::new();
    let mut basalt_tile = None;
    for (pos, tile) in world.terrain().iter() {
        if reserved.contains(&pos) {
            continue;
        }
        match tile {
            Terrain::MarsRegolith if regolith_tiles.len() < 32 => {
                reserved.insert(pos);
                regolith_tiles.push(pos);
            }
            Terrain::BasaltRidge if basalt_tile.is_none() => {
                basalt_tile = Some(pos);
            }
            _ => {}
        }
    }
    let basalt = basalt_tile.expect("mars_prototype map must contain basalt ridges");

    // 1. Place Chain 0 across ticks 0..20 (4 commands, alternating P1/P2).
    let c0 = chains[0];
    script.push((
        Tick(0),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: c0[0],
            kind: BuildingKind::Extractor,
        },
    ));
    script.push((
        Tick(5),
        PlayerId(2),
        PlayerCommand::PlaceBuilding {
            pos: c0[1],
            kind: BuildingKind::Conduit,
        },
    ));
    script.push((
        Tick(10),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: c0[2],
            kind: BuildingKind::Processor,
        },
    ));
    script.push((
        Tick(15),
        PlayerId(2),
        PlayerCommand::PlaceBuilding {
            pos: c0[3],
            kind: BuildingKind::ExportHub,
        },
    ));

    // 2. Deliberate same-tick race on an already occupied tile + basalt error + extractor-off-deposit error (3 commands).
    script.push((
        Tick(20),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: c0[1],
            kind: BuildingKind::Conduit,
        },
    ));
    script.push((
        Tick(25),
        PlayerId(2),
        PlayerCommand::PlaceBuilding {
            pos: basalt,
            kind: BuildingKind::Conduit,
        },
    ));
    script.push((
        Tick(30),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: regolith_tiles[0],
            kind: BuildingKind::Extractor,
        },
    ));

    // 3. Place Chain 1 across ticks 80..120 (4 commands).
    let c1 = chains[1];
    script.push((
        Tick(80),
        PlayerId(2),
        PlayerCommand::PlaceBuilding {
            pos: c1[0],
            kind: BuildingKind::Extractor,
        },
    ));
    script.push((
        Tick(90),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: c1[1],
            kind: BuildingKind::Conduit,
        },
    ));
    script.push((
        Tick(100),
        PlayerId(2),
        PlayerCommand::PlaceBuilding {
            pos: c1[2],
            kind: BuildingKind::Processor,
        },
    ));
    script.push((
        Tick(110),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: c1[3],
            kind: BuildingKind::ExportHub,
        },
    ));

    // 4. Place Chain 2 across ticks 260..320 (4 commands, after first checkpoint).
    let c2 = chains[2];
    script.push((
        Tick(260),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: c2[0],
            kind: BuildingKind::Extractor,
        },
    ));
    script.push((
        Tick(280),
        PlayerId(2),
        PlayerCommand::PlaceBuilding {
            pos: c2[1],
            kind: BuildingKind::Conduit,
        },
    ));
    script.push((
        Tick(300),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: c2[2],
            kind: BuildingKind::Processor,
        },
    ));
    script.push((
        Tick(320),
        PlayerId(2),
        PlayerCommand::PlaceBuilding {
            pos: c2[3],
            kind: BuildingKind::ExportHub,
        },
    ));

    // 5. Temporarily sever and restore Chain 1 conduit across ticks 400..440 (2 commands).
    script.push((
        Tick(400),
        PlayerId(2),
        PlayerCommand::DemolishBuilding { pos: c1[1] },
    ));
    script.push((
        Tick(440),
        PlayerId(1),
        PlayerCommand::PlaceBuilding {
            pos: c1[1],
            kind: BuildingKind::Conduit,
        },
    ));

    // 6. Fill the remaining 43 commands (total = 60) with interleaved conduit build, race, and demolish ops
    //    spread across ticks 460..970.
    let mut tick_cursor = 460u32;
    let mut tile_idx = 1usize;
    while script.len() < 60 {
        let pos = regolith_tiles[tile_idx % regolith_tiles.len()];
        tile_idx += 1;

        let remaining = 60 - script.len();
        if remaining >= 3 {
            // Same-tick race between P1 and P2 on `pos`, then P2 demolishes it 10 ticks later.
            script.push((
                Tick(tick_cursor),
                PlayerId(1),
                PlayerCommand::PlaceBuilding {
                    pos,
                    kind: BuildingKind::Conduit,
                },
            ));
            script.push((
                Tick(tick_cursor),
                PlayerId(2),
                PlayerCommand::PlaceBuilding {
                    pos,
                    kind: BuildingKind::Conduit,
                },
            ));
            script.push((
                Tick(tick_cursor + 10),
                PlayerId(2),
                PlayerCommand::DemolishBuilding { pos },
            ));
            tick_cursor += 25;
        } else {
            let player = if script.len().is_multiple_of(2) {
                PlayerId(1)
            } else {
                PlayerId(2)
            };
            script.push((
                Tick(tick_cursor),
                player,
                PlayerCommand::PlaceBuilding {
                    pos,
                    kind: BuildingKind::Conduit,
                },
            ));
            tick_cursor += 15;
        }
    }

    assert_eq!(script.len(), 60);
    script
}

#[test]
fn dual_world_1000_tick_parity_proof() {
    let profile_path = mars_profile_path();
    let profile_a =
        PlanetProfile::load_from_path(&profile_path).expect("load mars_prototype.ron for world A");
    let profile_b =
        PlanetProfile::load_from_path(&profile_path).expect("load mars_prototype.ron for world B");

    let mut world_a = SimWorld::new(profile_a);
    let mut world_b = SimWorld::new(profile_b);
    assert_eq!(world_a.state_hash(), world_b.state_hash());

    let commands = build_scripted_60_commands(&world_a);
    let mut cmd_idx = 0usize;
    let mut ok_count = 0usize;
    let mut err_count = 0usize;
    let mut peak_cps_milli = 0i64;
    let mut checkpoint_hashes: Vec<(u32, [u8; 32])> = Vec::new();

    for current_tick in 0..1_000u32 {
        while cmd_idx < commands.len() && commands[cmd_idx].0 == Tick(current_tick) {
            let (tick, player_id, cmd) = commands[cmd_idx];
            let res_a = world_a.apply_command(tick, player_id, cmd);
            let res_b = world_b.apply_command(tick, player_id, cmd);
            assert_eq!(
                res_a, res_b,
                "command #{cmd_idx} result diverged at tick {current_tick}"
            );
            if res_a.is_ok() {
                ok_count += 1;
            } else {
                err_count += 1;
            }
            cmd_idx += 1;
        }

        world_a.step();
        world_b.step();

        if world_a.treasury().credits_per_sec_milli > peak_cps_milli {
            peak_cps_milli = world_a.treasury().credits_per_sec_milli;
        }

        let completed_tick = world_a.tick().0;
        if matches!(completed_tick, 250 | 500 | 750 | 1_000) {
            let hash_a = world_a.state_hash();
            let hash_b = world_b.state_hash();
            assert_eq!(
                hash_a, hash_b,
                "dual-world state_hash diverged at tick {completed_tick}"
            );
            checkpoint_hashes.push((completed_tick, hash_a));
        }
    }

    assert_eq!(cmd_idx, 60, "all 60 scripted commands must have executed");
    assert_eq!(world_a.tick(), Tick(1_000));
    assert_eq!(world_b.tick(), Tick(1_000));
    assert_eq!(checkpoint_hashes.len(), 4);
    assert!(
        ok_count > 30,
        "expected mostly valid commands, got {ok_count}"
    );
    assert!(
        err_count > 5,
        "expected deliberate error/race commands, got {err_count}"
    );
    assert!(
        peak_cps_milli > 0,
        "factory chains must generate positive credits/sec"
    );
    assert!(
        world_a.treasury().lifetime_revenue_milli > 0,
        "world must accumulate export revenue"
    );
    // Confirm the world evolved meaningfully across every checkpoint.
    for pair in checkpoint_hashes.windows(2) {
        assert_ne!(
            pair[0].1, pair[1].1,
            "state hash should advance between tick {} and tick {}",
            pair[0].0, pair[1].0
        );
    }
}
