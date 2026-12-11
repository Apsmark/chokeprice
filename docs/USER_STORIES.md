# Chokeprice — Reverse-Engineered User Stories & Requirements Specification

**Document ID:** `SRS-CHOKEPRICE-001`  
**Baseline Codebase Audit:** Workspace `v0.1.0` (`sim_core`, `net_protocol`, `client_bevy`, `server_headless`)  
**Standards Conformance:** ISO/IEC/IEEE 29148:2018 (Requirements & Bidirectional Traceability), ISO/IEC 25010 (Quality Model), BDD/Gherkin (Acceptance Criteria)  

> **Reverse-Engineering Audit Note:** While `README.md` still carries a legacy *"Phase 0 repository foundation"* banner, static analysis of the workspace confirms that **Sessions 1 through 4 (the playable Martian vertical slice and authoritative UDP co-op lockstep multiplayer)** are fully implemented and covered by automated tests. Every story marked `Implemented & Verified` below corresponds directly to compiled modules and test assertions in the repository.

---

## 1. Coding & Classification Convention

1. **Immutability (ISO/IEC/IEEE 29148):** Assigned IDs (`HU-<DOM>-<NNN>`, `NFR-<QUAL>-<NNN>`) are permanent and never reassigned if a requirement is deprecated.
2. **Gap Numbering (`+010`):** Stories within each domain increment by `10` (`010`, `020`, `030`, ...) to permit logical insertion of future backlog items without breaking git commit or PR traceability.
3. **Lifecycle States:**
   - `Implemented & Verified` — Code exists in workspace crates, satisfies all Gherkin acceptance criteria, and passes workspace test/lint gates.
   - `In Progress` — Partial implementation present.
   - `Planned` — Backlog item not yet implemented.

---

## 2. Epic Summary & Delivery Matrix

| Epic ID | Domain | Scope | Stories / NFRs | Current Status |
| :--- | :--- | :--- | :--- | :--- |
| **`EP-FND`** | Foundation & Data Pipeline | Declarative `.ron` planet profiles, ASCII isometric atlas pipeline, mod manifests | `HU-FND-010` – `HU-FND-030` | `Implemented & Verified` |
| **`EP-SIM`** | Deterministic Simulation Core | Procedural mapgen, atomic commands, networks, 10 Hz economy, rulesets, `.cpsave` | `HU-SIM-010` – `HU-SIM-080` | `Implemented & Verified` |
| **`EP-VIS`** | Isometric Client & QoL HUD | 3-layer diamond tilemap, smooth camera, hotkeys/drag-paint, HUD, CLI launcher, state machine, RON menus & pause UI | `HU-VIS-010` – `HU-VIS-130` | `Implemented & Verified` |
| **`EP-NET`** | Co-op Lockstep Netcode | Lightyear `0.31` channels, authoritative server, late-join snapshots, mod handshake, dynamic lifecycle, multiplayer lobby & `.cpsave` hosting | `HU-NET-010` – `HU-NET-110` | `Implemented & Verified` |
| **`EP-PER`** | Persistence & Settings | Cross-platform paths, atomic `.cpsave` I/O, `SaveCatalog`, solo autosave, `UserSettings`, Save/Load/Settings UI | `HU-PER-010` – `HU-PER-100` | `Implemented & Verified` |
| **`EP-MOD`** | Mod Manager & Data-Pack Loader | Mod discovery, validation, `mods_enabled.ron`, layered RON data packs, `MenuScreen::Mods`, end-to-end mod-hash propagation | `HU-MOD-010` – `HU-MOD-040` | `Implemented & Verified` |
| **`EP-DEV`** | Observability & Quality Gates | `dev-brp` visual smoke checks, determinism, crate isolation, safety, licensing | `HU-DEV-010`, `NFR-*-010` | `Implemented & Verified` |

---

## 3. Functional User Stories (`HU-*`)

### Epic `EP-FND`: Foundation & Data-Driven Content Pipeline

#### `HU-FND-010` — Declarative RON Planet Profile Loading & Validation
* **Epic:** `EP-FND` | **Crate:** `sim_core`, `assets/` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** scenario designer or player, **I want** planet dimensions, RNG seed, resource densities, solar efficiency, and starting treasury capital to be loaded and validated from declarative `.ron` files, **so that** planetary parameters remain data-driven without recompiling simulation code.
* **Acceptance Criteria (Gherkin):**
  * **Given** a valid `.ron` file such as `assets/planets/mars_prototype.ron` (`64x64`, seed `3288334337`, iron `1000`, silicon `800`, solar `900`, starting credits `2000000`),  
    **When** `PlanetProfile::load_from_path` or `PlanetProfile::from_ron_str` is invoked,  
    **Then** it parses and validates all fields and returns a `PlanetProfile`.
  * **Given** a profile with blank `id`/`name`, dimensions outside `1..=256` (`MIN_MAP_DIM..=MAX_MAP_DIM`), or negative density/solar/credit values,  
    **When** `PlanetProfile::validate` runs,  
    **Then** it returns `Err(ProfileError::InvalidField(...))` without panicking.
* **Traceability:** `crates/sim_core/src/profile.rs` (`PlanetProfile`, `ProfileError`), `assets/planets/mars_prototype.ron`, tests `mars_prototype_ron_parses_cleanly`, `rejects_invalid_dimensions_and_negative_values`.

#### `HU-FND-020` — Isometric ASCII Tile Atlas Generation & Typed Index Catalog
* **Epic:** `EP-FND` | **Crate:** `client_bevy`, `tools/` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** developer, **I want** a deterministic atlas generator script and typed Rust index constants for terrain diamonds, CP437/ASCII building glyphs, and UI overlays, **so that** rendering code never relies on magic tile indices.
* **Acceptance Criteria (Gherkin):**
  * **Given** `tools/gen_atlas.py` and `crates/client_bevy/src/atlas.rs`,  
    **When** the client loads `assets/glyphs/chokeprice_iso_atlas.png` (`512x64` px, `8x2` grid of `64x32` px tiles),  
    **Then** indices `0..=15` map deterministically to terrain (`TILE_MARS_REGOLITH`..`TILE_GEOTHERMAL_VENT`), highlights (`TILE_CLAIMED_BORDER`..`TILE_INVALID_HIGHLIGHT`), and ASCII glyphs (`#`, `=`, `^`, `$`, `!`, `@`, `*`, `?`).
* **Traceability:** `tools/gen_atlas.py`, `crates/client_bevy/src/atlas.rs` (`ATLAS_ASSET_PATH`, `TILE_*` constants).

#### `HU-FND-030` — Declarative Mod Manifests & Deterministic Mod-Set Hashing
* **Epic:** `EP-FND` | **Crate:** `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player or mod author, **I want** mod manifests (`id`, `name`, `version`, `author`, `description`, `min_game_version`, `dependencies`) validated in pure Rust and summarized into an order-independent `blake3` `mod_set_hash`, **so that** saves and multiplayer peers verify exact mod parity deterministically.
* **Acceptance Criteria (Gherkin):**
  * **Given** valid `mod.ron` text with required `id`, `name`, `version` and optional metadata,  
    **When** `ModManifest::from_ron_str` and `ModManifest::validate` execute,  
    **Then** valid manifests parse cleanly, while blank names, malformed IDs, invalid `MAJOR.MINOR.PATCH` semver strings, self-dependencies, or duplicate dependencies return `Err(ModManifestError)`.
  * **Given** a set of `ModStamp` entries in any order,  
    **When** `compute_mod_set_hash(&mods)` runs,  
    **Then** it sorts entries canonically and produces a deterministic 32-byte `blake3` digest (and `vanilla_mod_set_hash()` for `&[]`).
* **Traceability:** `crates/sim_core/src/mods.rs` (`ModManifest`, `ModStamp`, `ModManifestError`, `compute_mod_set_hash`, `vanilla_mod_set_hash`), tests `valid_manifest_ron_parses_with_optional_defaults`, `rejects_invalid_id_blank_name_bad_semver_self_and_duplicate_dependencies`, `compute_mod_set_hash_is_order_independent`, `compute_mod_set_hash_changes_when_id_version_or_content_hash_differs`, `vanilla_mod_set_hash_is_deterministic_and_distinct_from_non_empty_set`.

---

### Epic `EP-SIM`: Deterministic Factory & Economy Simulation (`sim_core`)

#### `HU-SIM-010` — Seeded Procedural Planet Terrain Generation
* **Epic:** `EP-SIM` | **Crate:** `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** each planet seed to deterministically generate Martian regolith, impassable basalt ridges, and clustered iron and silicon deposits while keeping the center spawn zone clear, **so that** every run offers fair starting ground and bit-identical terrain across all peers.
* **Acceptance Criteria (Gherkin):**
  * **Given** a `PlanetProfile` with `seed = S` and dimensions `width x height`,  
    **When** `TerrainGrid::generate(&profile)` executes using `ChaCha8Rng`,  
    **Then** it carves meandering `BasaltRidge` obstacles (`(area / 450).clamp(1, 24)` ridges) outside the `5x5` center safe zone (`in_center_safe_zone`) and grows connected clusters of `IronSeam` (`6..=14` tiles) and `SiliconVein` (`5..=12` tiles) proportional to `iron_density_milli` and `silicon_density_milli`.
  * **Given** two runs initialized with the exact same `PlanetProfile`,  
    **When** `TerrainGrid::generate` completes,  
    **Then** both grids are bit-for-bit identical across platforms.
* **Traceability:** `crates/sim_core/src/mapgen.rs` (`TerrainGrid`, `carve_basalt_ridge`, `grow_resource_cluster`), tests `same_seed_produces_bit_identical_terrain`, `mars_prototype_generates_all_four_clustered_terrain_types`.

#### `HU-SIM-020` — Atomic Building Placement & Demolition with Precondition Validation
* **Epic:** `EP-SIM` | **Crate:** `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** structure placement and demolition commands to validate tick synchronization, bounds, terrain buildability, resource deposit requirements, occupancy, and treasury credits atomically, **so that** invalid or conflicting actions fail cleanly without corrupting simulation state.
* **Acceptance Criteria (Gherkin):**
  * **Given** `PlayerCommand::PlaceBuilding { pos, kind }` at `tick`,  
    **When** `SimWorld::apply_command` executes,  
    **Then** it validates `tick == self.tick` (`StaleTick`), in-bounds coordinates (`OutOfBounds`), `terrain.is_buildable()` (`UnbuildableTerrain` on `BasaltRidge`), empty tile (`TileOccupied`), deposit presence when `kind == BuildingKind::Extractor` (`NoResourceDeposit`), and `credits_milli >= kind.build_cost_milli()` (`InsufficientCredits`, where `Extractor = 100.000`, `Conduit = 5.000`, `Processor = 250.000`, `ExportHub = 400.000`).
  * **Given** all placement preconditions pass,  
    **When** the command commits,  
    **Then** `credits_milli` is reduced by `cost_milli`, the `Building` is inserted with `placed_by = player_id`, and `SimEvent::BuildingPlaced` is returned.
  * **Given** `PlayerCommand::DemolishBuilding { pos }` on an occupied tile,  
    **When** `SimWorld::apply_command` commits,  
    **Then** the building is removed, `50%` of its build cost (`demolish_refund_milli`) is refunded to `CompanyTreasury`, and `SimEvent::BuildingDemolished` is returned.
  * **Given** any precondition check fails,  
    **When** `Err(CommandError)` is returned,  
    **Then** `SimWorld::state_hash()` remains completely unchanged.
* **Traceability:** `crates/sim_core/src/command.rs` (`PlayerCommand`, `SimEvent`, `CommandError`), `crates/sim_core/src/economy.rs` (`COST_*_MILLI`), `crates/sim_core/src/world.rs` (`SimWorld::apply_command`), tests `rejects_invalid_commands_without_mutating_state_hash`, `place_deducts_exact_cost_and_demolish_refunds_fifty_percent`, `atomic_race_two_players_same_tile_same_tick`, `atomic_race_two_players_last_credits_same_tick`.

#### `HU-SIM-030` — Deterministic 4-Connected Building Network Partitioning
* **Epic:** `EP-SIM` | **Crate:** `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** factory builder, **I want** orthogonally adjacent structures (`Extractor`, `Conduit`, `Processor`, `ExportHub`) to automatically merge into connected networks with deterministic canonical IDs, **so that** logistics routing works without manual pipe-direction micro-management.
* **Acceptance Criteria (Gherkin):**
  * **Given** a `BTreeMap<TilePos, Building>` on a `width x height` grid,  
    **When** `compute_networks` runs BFS in ascending `TilePos` order,  
    **Then** every 4-connected component of buildings is assigned `NetworkId(min_tile_pos)` where `min_tile_pos` is the lexicographically smallest coordinate in that component.
  * **Given** two disjoint networks bridged by placing a `Conduit` between them,  
    **When** `compute_networks` recomputes,  
    **Then** all tiles in both components unify under the smaller `NetworkId`, while unrelated components keep their existing `NetworkId`.
* **Traceability:** `crates/sim_core/src/network.rs` (`compute_networks`), `crates/sim_core/src/types.rs` (`NetworkId`), tests `disjoint_components_merge_when_bridged_by_conduit`, `untouched_component_keeps_stable_network_id`.

#### `HU-SIM-040` — 10 Hz Production Chain & Shared Treasury Revenue Simulation
* **Epic:** `EP-SIM` | **Crate:** `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** company operator, **I want** connected networks of Extractors, Processors, and Export Hubs to mine ore, smelt Refined Alloy at a 2:1 ratio, sell exports into the shared treasury, and track rolling 1-second income rate on every 10 Hz tick, **so that** factory throughput translates directly into capital growth.
* **Acceptance Criteria (Gherkin):**
  * **Given** a connected network with solar efficiency `solar > 0`, an `Extractor` on a resource seam, a `Processor`, and an `ExportHub`,  
    **When** `SimWorld::step()` advances one 10 Hz tick:  
    1. Each `Extractor` mines `200 * density * solar` milli-ore into `buffer_milli` (capped at `2_000` milli-ore).  
    2. Each `Processor` draws up to `200 * solar` milli-ore from connected extractors (Iron seams first, then Silicon veins, in ascending `TilePos` order) and smelts `ORE_PER_ALLOY (2)` ore into `1` `RefinedAlloy`.  
    3. `ExportHub`s distribute `network_alloy_milli` evenly via ceiling division and sell each `1.000` alloy for `15.000` credits (`ALLOY_PRICE_MILLI = 15_000`).
  * **Given** tick income `tick_income_milli` is recorded,  
    **When** `CompanyTreasury::record_tick_income` updates the 10-slot circular buffer (`income_ring`),  
    **Then** `credits_milli`, `lifetime_revenue_milli`, `lifetime_alloy_exported_milli`, and rolling `credits_per_sec_milli` reflect exact fixed-point totals.
* **Traceability:** `crates/sim_core/src/world.rs` (`SimWorld::step`, `CompanyTreasury`), `crates/sim_core/src/economy.rs`, tests `connected_chain_extracts_smelts_exports_and_tracks_rolling_rate`, `silicon_vein_chain_and_zero_solar_stall`.

#### `HU-SIM-050` — Per-Building Operational Stall Diagnostics
* **Epic:** `EP-SIM` | **Crate:** `sim_core` | **Priority:** `Should Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** disconnected, unpowered, or input-starved buildings to record explicit stall reasons (`NoPowerOrLink` or `NoInput`) on every tick, **so that** production bottlenecks are immediately diagnosable.
* **Acceptance Criteria (Gherkin):**
  * **Given** a planet with `solar_efficiency_milli == 0` OR a production building missing its required network counterpart (`Extractor` without `Processor`, `Processor` without `ExportHub`, `ExportHub` without `Processor`),  
    **When** `SimWorld::step()` runs,  
    **Then** `building.stall` is set to `Some(StallReason::NoPowerOrLink)`.
  * **Given** a linked `Processor` or `ExportHub` that receives `0` ore/alloy on a tick (or an `Extractor` with `0` yield),  
    **When** `SimWorld::step()` runs,  
    **Then** `building.stall` is set to `Some(StallReason::NoInput)`, whereas passive `Conduit` tiles always clear `stall = None`.
* **Traceability:** `crates/sim_core/src/types.rs` (`StallReason`), `crates/sim_core/src/world.rs` (`SimWorld::step`), test `stall_reasons_for_unlinked_and_starved_buildings`.

#### `HU-SIM-060` — Canonical Postcard World Serialization & Blake3 State Hashing
* **Epic:** `EP-SIM` | **Crate:** `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** deterministic simulation engine, **I want** canonical byte serialization and cryptographic `blake3` world hashing over `tick`, `profile`, `terrain`, `buildings`, and `treasury`, **so that** snapshots and lockstep checksums verify state equivalence in $O(N)$ time.
* **Acceptance Criteria (Gherkin):**
  * **Given** any `SimWorld` instance,  
    **When** `canonical_bytes()` and `state_hash()` are called,  
    **Then** `state_hash()` equals `*blake3::hash(&world.canonical_bytes()).as_bytes()`.
  * **Given** canonical bytes transmitted over the network,  
    **When** `SimWorld::from_canonical_bytes(&bytes)` decodes them,  
    **Then** it validates `PlanetProfile`, verifies `terrain.len() == width * height`, recomputes `networks`, and produces an identical `state_hash()`.
* **Traceability:** `crates/sim_core/src/world.rs` (`SimWorld::canonical_bytes`, `from_canonical_bytes`, `state_hash`, `SnapshotError`), test `state_hash_matches_canonical_postcard_bytes_and_changes_on_mutation`.

#### `HU-SIM-070` — Versioned Binary `.cpsave` Envelope, Header Peek & Hash-Verified Load
* **Epic:** `EP-SIM` | **Crate:** `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** solo or co-op player, **I want** simulations saved and loaded via a versioned binary `.cpsave` envelope (`CPSV`, version `1`, postcard `SaveHeader`, canonical `SimWorld` payload) with caller-supplied timestamps and `blake3` verification, **so that** save browsers can peek metadata quickly without loading the world and corrupted saves are rejected cleanly.
* **Acceptance Criteria (Gherkin):**
  * **Given** a `SimWorld`, `save_name`, caller-supplied `saved_unix_secs: u64`, and `active_mods: &[ModStamp]`,  
    **When** `encode_save` runs,  
    **Then** it emits `[b"CPSV", 1u32.to_le_bytes(), header_len_le, postcard(SaveHeader), world.canonical_bytes()]` without calling any wall-clock API inside `sim_core`.
  * **Given** encoded `.cpsave` bytes,  
    **When** `peek_header(bytes)` runs,  
    **Then** it validates magic, version, and bounded header length and returns `SaveHeader` without deserializing the `SimWorld` payload.
  * **Given** valid or tampered `.cpsave` bytes,  
    **When** `decode_save(bytes)` runs,  
    **Then** valid saves restore an identical `SimWorld` with matching `state_hash`, while invalid magic, unsupported version, truncated frames, payload corruption, or `state_hash` mismatch return `Err(SaveError)`.
* **Traceability:** `crates/sim_core/src/save.rs` (`SaveHeader`, `SaveError`, `encode_save`, `peek_header`, `decode_save`), tests `encode_and_decode_round_trip_preserves_world_and_post_load_determinism`, `peek_header_decodes_metadata_without_touching_world_payload`, `rejects_invalid_magic_future_version_zero_version_and_truncated_bytes`, `decode_save_rejects_payload_bitflip_and_state_hash_mismatch`.

#### `HU-SIM-080` — Data-Driven Fixed-Point `RulesetConfig` & Layered `RulesetOverride` Economy Overrides
* **Epic:** `EP-SIM` | **Crate:** `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** mod author or balance designer, **I want** building costs, demolition refund ratios, extraction rates, buffer caps, smelting ratios, and export prices parameterized by a RON-deserializable `RulesetConfig` and layerable `RulesetOverride` embedded in `SimWorld`, **so that** multiple mods can override economy tuning deterministically in load order without breaking vanilla defaults.
* **Acceptance Criteria (Gherkin):**
  * **Given** `RulesetConfig::default()`, a partial `RulesetConfig::from_ron_str`, or sequential `RulesetOverride::from_ron_str` patches applied via `RulesetConfig::apply_override`,  
    **When** parsing and `validate()` execute,  
    **Then** unspecified fields retain prior/vanilla `COST_*` / rate constants while invalid values (negative costs/rates, refund ratio outside `0..=1_000`, `ore_per_alloy < 1`) return `Err(RulesetError)` without mutating state.
  * **Given** `SimWorld::with_ruleset(profile, ruleset)`,  
    **When** commands are applied, ticks step, and `canonical_bytes()` / `state_hash()` run,  
    **Then** the custom ruleset governs costs, refunds, throughput, HUD tool-cost display, and state hashes, while `SimWorld::new(profile)` remains bit-identical to vanilla defaults.
* **Traceability:** `crates/sim_core/src/economy.rs` (`RulesetConfig`, `RulesetOverride`, `RulesetError`), `crates/sim_core/src/world.rs` (`SimWorld::with_ruleset`, `SimWorld::ruleset`), `crates/client_bevy/src/hud.rs` (`format_tool_banner`), tests `economy::tests::layered_overrides_preserve_earlier_fields_and_latest_wins`, `world::tests::sim_world_with_custom_ruleset_overrides_costs_production_and_state_hash`.

---

### Epic `EP-VIS`: Isometric ASCII Viewport, Controls & QoL HUD (`client_bevy`)

#### `HU-VIS-010` — Read-Only 3-Layer Isometric Diamond Tilemap Renderer
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** the Martian surface, structures, and interactive overlays rendered on three distinct `Z`-ordered isometric diamond layers that mirror `LocalSimWorld` read-only, **so that** glyphs never z-fight and UI/rendering code cannot mutate simulation state.
* **Acceptance Criteria (Gherkin):**
  * **Given** `IsometricMapPlugin` running with `TilemapType::Isometric(IsoCoordSystem::Diamond)` (`64x32` px tiles, `TilemapAnchor::Center`),  
    **When** `LocalSimWorld` updates,  
    **Then** Layer 0 (`TerrainTilemap`, `Z = 0.0`) renders terrain diamonds, Layer 1 (`BuildingTilemap`, `Z = 1.0`) diff-syncs ASCII structure glyphs (`#`, `=`, `^`, `$`), and Layer 2 (`OverlayTilemap`, `Z = 2.0`) renders stalled `!` alerts, remote peer `@` cursors, and hover highlights (`TILE_HOVER_HIGHLIGHT` vs. `TILE_INVALID_HIGHLIGHT`).
  * **Given** any screen cursor position inside the viewport,  
    **When** `update_hovered_tile` projects viewport coordinates into isometric map space,  
    **Then** `HoveredTile` resolves the exact `(x, y)` `TilePos` across all `64x64` tiles or `None` outside the diamond.
* **Traceability:** `crates/client_bevy/src/map.rs` (`IsometricMapPlugin`, `TerrainLayer`, `BuildingLayer`, `OverlayLayer`, `update_hovered_tile`, `diff_sync_tilemap_layer`), `crates/client_bevy/src/sim.rs` (`LocalSimWorld`), test `isometric_diamond_picking_round_trips_every_tile`.

#### `HU-VIS-020` — Smooth Orthographic Pan & Zoom Camera Controls
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** smooth keyboard panning, 1:1 middle-mouse drag panning, and scroll-wheel zooming centered initially on the map midpoint, **so that** I can inspect individual machines or survey the full `64x64` planet effortlessly.
* **Acceptance Criteria (Gherkin):**
  * **Given** `CameraControlsPlugin` at `Startup`,  
    **When** `MainCamera` (`Camera2d`) spawns,  
    **Then** it centers on tile `(width / 2, height / 2)` at `DEFAULT_ZOOM_SCALE = 1.0`.
  * **Given** player input during `Update`,  
    **When** pressing `WASD`/Arrow keys (`520.0` u/s), dragging Middle Mouse (1:1 world-delta grab), or scrolling mouse wheel/trackpad (`0.88` zoom factor per notch),  
    **Then** `CameraController` clamps scale within `0.5..=3.5` (`MIN_ZOOM_SCALE..=MAX_ZOOM_SCALE`) and interpolates smoothly via frame-rate-independent exponential smoothing (`LAMBDA = 14.0`).
* **Traceability:** `crates/client_bevy/src/camera.rs` (`CameraControlsPlugin`, `MainCamera`, `CameraController`, `camera_controls`).

#### `HU-VIS-030` — Construction Hotkeys (`1`–`4`), Click Placement, Orthogonal Conduit Drag-Paint & Demolish
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** instant hotkeys (`1`–`4`) to switch building tools, left-click to place structures, left-drag to paint unbroken orthogonal conduit lines, and right-click to demolish structures, **so that** building long logistics networks requires minimal clicks.
* **Acceptance Criteria (Gherkin):**
  * **Given** `InputPlugin` active and the pointer not hovering over a UI `Node`,  
    **When** pressing `1`–`4` (or `Numpad1`–`4`),  
    **Then** `SelectedTool` switches between `Extractor`, `Conduit`, `Processor`, and `ExportHub`.
  * **Given** `SelectedTool` is `BuildingKind::Conduit` and Left Mouse is held while dragging across tiles,  
    **When** `orthogonal_path_steps(prev, current)` computes intermediate coordinates,  
    **Then** an unbroken 4-connected Manhattan sequence of `PlaceBuilding { kind: Conduit }` commands is queued with `suppress_occupied_toast = true`.
  * **Given** Right Mouse is clicked over a valid map tile,  
    **When** `handle_build_mouse_input` runs,  
    **Then** `PlayerCommand::DemolishBuilding { pos }` is pushed to `PendingCommands`.
* **Traceability:** `crates/client_bevy/src/input.rs` (`InputPlugin`, `SelectedTool`, `handle_tool_hotkeys`, `handle_build_mouse_input`, `orthogonal_path_steps`), test `orthogonal_drag_path_is_four_connected_without_gaps`.

#### `HU-VIS-040` — Live Economy Top-Bar HUD, Tile Inspector & Auto-Dismissing Error Toasts
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** a clean top bar displaying planet name, live credits (`+X.XXX cr/s`), active tool cost, and multiplayer sync badge, alongside a bottom-left tile inspector and auto-fading error toasts, **so that** all economic and operational diagnostics are visible at a glance.
* **Acceptance Criteria (Gherkin):**
  * **Given** `HudPlugin` initialized at `Startup`,  
    **When** simulation or input state changes,  
    **Then** `TopBarHud` displays formatted milli-credits (`2,000.000`, `+13.500 cr/s`), active tool `[key] Name (glyph) cost cr`, and peer/sync status (`Mode: SOLO`, `CONNECTING`, `SYNC OK`, or `DESYNC @ tN`).
  * **Given** the cursor hovers over tile `(x, y)`,  
    **When** `update_status_bar` runs,  
    **Then** `StatusBar` displays `Tile (XX, YY) | <Terrain>` plus `| <Building> (Active)` or `| <Building> (STALLED: <Reason>)`, or `Tile (--, --) | Off Map` when off-grid.
  * **Given** a command fails validation or a network error occurs,  
    **When** `HudToast::show` is triggered,  
    **Then** `ErrorToast` becomes `Visibility::Visible` with `! <message>` and automatically hides after `2.5` seconds (`TOAST_DURATION_SECS`).
* **Traceability:** `crates/client_bevy/src/hud.rs` (`HudPlugin`, `TopBarHud`, `ErrorToast`, `StatusBar`, `format_milli`), `crates/client_bevy/src/sim.rs` (`HudToast`), test `formats_milli_units_cleanly`.

#### `HU-VIS-050` — Multi-Mode Client CLI Launcher (`MainMenu`, `--solo`, `--host`, `--join`, `--load`)
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** `client_bevy` to open in `AppState::MainMenu` when launched without mode flags while supporting `--solo`, `--host`, `--join`, and `--load <save.cpsave>` CLI fast-paths directly into a session, **so that** players get a clean menu flow by default without losing headless/co-op/saved-world CLI launch workflows.
* **Acceptance Criteria (Gherkin):**
  * **Given** CLI arguments passed to `parse_args_from`,  
    **When** no mode flag is given,  
    **Then** `ClientCli` configures `LaunchMode::MainMenu` (`AppState::MainMenu`), whereas `--solo`, `--host [--port 5000] [--bind 0.0.0.0] [--name P1]`, `--join <ip:port> [--name Peer] [--client-id <u64>]`, or `--load <save.cpsave>` (compatible with `--solo`/`--host`) configure `LaunchMode::Solo`/`Host`/`Join` and jump straight to `AppState::InGame` or `AppState::Connecting` with descriptive window titles (`[SOLO]`, `[HOST :port]`, or `[JOIN addr]`).
  * **Given** conflicting mode flags (e.g. `--host` combined with `--join` or `--solo`, or `--load` combined with `--join` or `--planet`),  
    **When** `parse_args_from` runs,  
    **Then** it rejects the invocation with a clear error message.
* **Traceability:** `crates/client_bevy/src/cli.rs` (`ClientCli`, `LaunchMode`, `parse_args_from`), `crates/client_bevy/src/main.rs`, tests `cli::tests::{parses_solo_host_and_join_modes, parses_load_with_solo_and_host_and_rejects_conflicts, rejects_conflicting_mode_flags}`.

#### `HU-VIS-060` — Hierarchical Client State Machine (`AppState`, `MenuScreen`, `PlayState`, `ActiveSessionConfig`)
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** a Bevy `0.20` hierarchical state machine separating `MainMenu`, `Connecting`, and `InGame` with scoped `MenuScreen` and `PlayState` sub-states and an `ActiveSessionConfig` resource, **so that** menus, connection handshakes, gameplay, and pause overlays transition cleanly without redundant `OnEnter`/`OnExit` churn.
* **Acceptance Criteria (Gherkin):**
  * **Given** `StatePlugin` registered on `client_bevy`,  
    **When** `AppState` is `MainMenu`,  
    **Then** `State<MenuScreen>` exists (`Home`, `NewGame`, `LoadGame`, `Multiplayer`, `Mods`, `Settings`, `About`) and `State<PlayState>` does not exist.
  * **Given** `AppState` transitions into `InGame` (via `NextState::set_if_different`),  
    **When** `OnEnter(AppState::InGame)` executes,  
    **Then** `State<PlayState>` exists (`Running` / `Paused`), `State<MenuScreen>` is removed, and `InGameEnterSet::PrepareSession` hydrates `LocalSimWorld` and `NetSessionState` from `ActiveSessionConfig` before `InGameEnterSet::SpawnView` runs.
* **Traceability:** `crates/client_bevy/src/state.rs` (`AppState`, `MenuScreen`, `PlayState`, `ActiveSessionConfig`, `SessionWorldSource`, `InGameEnterSet`, `StatePlugin`), test `main::tests::repeated_state_cycling_leaves_zero_leaked_entities_or_duplicate_resources`.

#### `HU-VIS-070` — Scoped `InGame` Map, Camera, Input, HUD & Pause Lifecycle Teardown
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player switching between matches or pausing, **I want** tilemaps and HUD to spawn on `OnEnter(AppState::InGame)` and despawn cleanly on `OnExit(AppState::InGame)` while keeping one persistent `MainCamera` and pausing only local world input during co-op, **so that** repeated sessions never leak entities or stale caches and multiplayer stays synchronized when paused.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MainCamera` (`Camera2d`) spawned once at `Startup`,  
    **When** entering `AppState::InGame`,  
    **Then** `recenter_camera_on_enter` centers `MainCamera` on the active map and resets zoom to `DEFAULT_ZOOM_SCALE`, `spawn_tilemaps` spawns the 3 layers and `DespawnOnExit(AppState::InGame)` tiles, and `spawn_hud` spawns `TopBarHud`, `ErrorToast`, and `StatusBar`.
  * **Given** `PlayState::Paused` while `AppState::InGame`,  
    **When** frames and fixed ticks run,  
    **Then** `camera_controls`, `InputPlugin`, and `run_solo_sim_tick` are gated off in Solo mode, whereas Host/Join multiplayer continues ticking and mirroring incoming network updates with local world input blocked.
  * **Given** `AppState` exits `InGame` back to `MainMenu`,  
    **When** `OnExit(AppState::InGame)` finishes,  
    **Then** all tilemap layers/tiles, `PeerCursorLabel`s, and HUD nodes are despawned, `TerrainLayerEpoch`, `BuildingLayerMirror`, `OverlayLayerMirror`, `PeerLabelEntities`, `HoveredTile`, `PendingCommands`, `HudToast`, `ConduitDragState`, and `SelectedTool` are reset, and `MainCamera` persists cleanly.
* **Traceability:** `crates/client_bevy/src/camera.rs`, `map.rs`, `hud.rs`, `input.rs`, `sim.rs`, test `main::tests::repeated_state_cycling_leaves_zero_leaked_entities_or_duplicate_resources`, `brp-visual-smoke`.

#### `HU-VIS-080` — Declarative RON UI Theme & Menu Layout with Compiled Fallbacks
* **Epic:** `EP-VIS` | **Crate:** `client_bevy`, `assets/` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** developer or designer, **I want** UI palette, typography, sizing, and Home/Pause menu item lists loaded and validated from `assets/ui/theme.ron` and `assets/ui/menus.ron` with safe compiled fallback defaults, **so that** menus stay data-driven and match the HUD aesthetic without startup panics if RON files are missing or edited improperly.
* **Acceptance Criteria (Gherkin):**
  * **Given** valid or partial `assets/ui/theme.ron` and `assets/ui/menus.ron` files,  
    **When** `MenuUiPlugin` initializes `UiTheme` and `MenuLayout`,  
    **Then** `UiTheme::from_ron_str` and `MenuLayout::from_ron_str` validate color channel bounds (`0.0..=1.0`), positive dimensions/font sizes, and non-empty unique menu items while applying `#[serde(default)]` for omitted fields.
  * **Given** missing, unreadable, malformed, or invalid `.ron` files,  
    **When** `UiTheme::load_or_default` or `MenuLayout::load_or_default` runs,  
    **Then** it logs a warning and returns `UiTheme::default()` / `MenuLayout::default()` cleanly.
* **Traceability:** `assets/ui/theme.ron`, `assets/ui/menus.ron`, `crates/client_bevy/src/ui/mod.rs` (`UiTheme`, `MenuLayout`, `MenuUiPlugin`), tests `ui::tests::{theme_ron_parses_valid_palette_and_partial_overrides, theme_fallback_returns_compiled_defaults_on_malformed_invalid_or_missing_ron, menu_layout_ron_parses_declaratively_and_defaults_enabled_true, menu_layout_fallback_returns_compiled_defaults_on_malformed_empty_or_missing_ron}`.

#### `HU-VIS-090` — Reusable Pure-ECS Widget Kit & Keyboard Focus Routing
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** UI developer, **I want** reusable pure-data widget components (`MenuButton`, `TextField`, `ToggleControl`, `StepperControl`) driven by Bevy `0.20` flat picking observers (`On<PointerClick>` / `PointerOver` / `PointerOut`) and `MessageReader<KeyboardInput>`, **so that** menus share consistent Martian slate/amber interactions without OOP hierarchies or legacy `Interaction` polling.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MenuButton`, `ToggleControl`, or `StepperDeltaButton` entities spawned via `widgets.rs` builders,  
    **When** hovered or primary-clicked,  
    **Then** global picking observers update hover styling, stop event propagation, clear `FocusedField`, and emit typed `MenuAction` messages (ignoring disabled buttons).
  * **Given** a focused `TextField` with `InputFilter` (`AnyPrintable`, `DigitsOnly`, `AsciiIdent`, `HostPort`) and `max_len`,  
    **When** `KeyboardInput` events arrive,  
    **Then** disallowed characters/control codes are rejected, `Backspace` pops safely, and `Esc` clears focus while setting `UiEscIntercepted` for that frame so outer `Esc` navigation does not fire simultaneously.
* **Traceability:** `crates/client_bevy/src/ui/widgets.rs` (`MenuButton`, `TextField`, `InputFilter`, `FocusedField`, `UiEscIntercepted`, `ToggleControl`, `StepperControl`), tests `ui::widgets::tests::*`.

#### `HU-VIS-100` — Data-Driven Main Menu Home Screen & Save-Aware Navigation
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player launching `client_bevy`, **I want** a clean Martian-themed Home screen built from `menus.ron` where `Continue` automatically disables when no valid `.cpsave` files exist and launches the newest valid save when present, **so that** menu flow is clear, responsive, and leak-free.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MenuScreen::Home` entered inside `AppState::MainMenu`,  
    **When** `spawn_home_menu` scans `SavesRootDir` via `sim_core::peek_header`,  
    **Then** `MainMenuRoot` renders `menus.ron::main_items`, disabling or hiding `Continue` when no valid `.cpsave` exists (`NO SAVES` badge) and loading the newest valid `.cpsave` into `SessionWorldSource::PreloadedWorld` (`AppState::InGame`) when clicked.
  * **Given** sub-screens (`NewGame`, `About`, or navigable `LoadGame`/`Multiplayer`/`Mods`/`Settings` panels),  
    **When** clicking `Back` or pressing `Esc`,  
    **Then** `MenuScreen` returns cleanly to `Home` and `DespawnOnExit` tears down the exited screen tree with zero leaked entities.
* **Traceability:** `crates/client_bevy/src/ui/main_menu.rs` (`MainMenuRoot`, `PlaceholderScreenRoot`, `spawn_home_menu`), `crates/client_bevy/src/ui/save_browser.rs` (`SaveCatalog` Continue dispatch), tests `ui::main_menu::tests::{home_continue_disables_without_saves_and_loads_latest_save_when_present, home_continue_corrupt_newest_shows_banner_and_stays_in_menu}`, `main::tests::repeated_state_cycling_leaves_zero_leaked_entities_or_duplicate_resources`.

#### `HU-VIS-110` — New Game Planet Selector, Editable Seed & Solo Launch
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player starting a new expedition, **I want** to browse validated planet profiles from `assets/planets/*.ron` (and mod planet directories), inspect planetary stats, edit or randomize the numeric seed, and launch a Solo run, **so that** every expedition starts with chosen terrain parameters.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MenuScreen::NewGame` entered,  
    **When** `discover_planets_with_mod_dirs` scans `assets/planets/*.ron` and optional mod planet paths,  
    **Then** `NewGameMenuRoot` lists valid planets, displays dimensions, iron/silicon densities, solar efficiency, and starting credits (`format_milli`), and populates the `DigitsOnly` seed `TextField`.
  * **Given** a selected planet and valid numeric seed (or **Randomize** button click),  
    **When** **Start Game** (`MenuAction::StartSoloGame`) is triggered,  
    **Then** `ActiveSessionConfig` updates to `SessionMode::Solo` with the chosen profile and seed and transitions to `AppState::InGame`, whereas invalid `u64` overflow seeds surface inline `SeedValidationText` without panicking.
* **Traceability:** `crates/client_bevy/src/ui/main_menu.rs` (`NewGameMenuRoot`, `NewGameState`, `discover_planets_with_mod_dirs`), test `ui::main_menu::tests::new_game_discovers_planets_randomizes_seed_and_starts_solo_session`.

#### `HU-VIS-120` — About Screen (Version, Controls & Three-Layer Licensing Notice)
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Should Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player or contributor, **I want** an About screen showing the build version, full keyboard/mouse controls, and the repository's three-layer licensing and trademark notice, **so that** controls and legal attributions are transparent inside the client.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MenuScreen::About` entered,  
    **When** `spawn_about_menu` runs,  
    **Then** `AboutMenuRoot` renders `env!("CARGO_PKG_VERSION")`, aligned controls (`WASD`/Arrows/MMB pan, Scroll zoom, `1`–`4` tools, `LMB`/`RMB`, `Esc` pause), and explicit notices for `MPL-2.0` (`LICENSE`), All Rights Reserved `assets/` (`assets/LICENSE-ASSETS`), and reserved `Apsmark`/`Chokeprice` marks (`TRADEMARKS.md`).
* **Traceability:** `crates/client_bevy/src/ui/main_menu.rs` (`AboutMenuRoot`, `spawn_about_menu`), `brp-visual-smoke` inspection (`/tmp/chokeprice-about.png`).

#### `HU-VIS-130` — In-Game `Esc` Pause Overlay, Session Return & Clean Desktop Exit
* **Epic:** `EP-VIS` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player in a Solo or Co-op session, **I want** `Esc` to toggle a translucent pause overlay from `menus.ron` (respecting focused inputs and sub-panels first) with Resume, Return to Menu, and clean socket-closing Exit to Desktop actions, **so that** pausing, leaving matches, and quitting never leave leaked entities or lingering sockets.
* **Acceptance Criteria (Gherkin):**
  * **Given** `AppState::InGame` active,  
    **When** `Esc` is pressed without an active `FocusedField` (`UiEscIntercepted == false`) or `PauseSubPanel`,  
    **Then** `PlayState` toggles between `Running` and `Paused` via `NextState::set_if_different`, spawning `PauseMenuRoot` (`GlobalZIndex(20)`) on `OnEnter(PlayState::Paused)` and despawning cleanly on `OnExit(PlayState::Paused)`.
  * **Given** **Return to Menu** or **Exit to Desktop** selected on the Pause (or Home) menu,  
    **When** `dispatch_menu_actions` handles the action,  
    **Then** `ReturnToMainMenu` transitions cleanly to `AppState::MainMenu` (triggering full tilemap/HUD/network teardown so any active Host UDP port is immediately rebindable even with connected peers), and `ExitToDesktop` invokes `shutdown_active_network_session` before emitting `AppExit::Success`.
* **Traceability:** `crates/client_bevy/src/ui/pause_menu.rs` (`PauseMenuRoot`, `PauseSubPanel`, `handle_pause_escape`, `spawn_pause_menu`), `crates/client_bevy/src/net.rs` (`shutdown_active_network_session`), tests `ui::pause_menu::tests::{escape_priority_defocuses_field_before_toggling_play_state_paused_and_resumed, pause_return_to_menu_and_exit_to_desktop_clean_up_session_and_emit_app_exit}`, `main::tests::pause_return_to_menu_releases_host_port_with_connected_peer_and_rehosts_same_port`.

---

### Epic `EP-NET`: Authoritative Multiplayer Lockstep & Desync Diagnostics

#### `HU-NET-010` — Dual-Channel Lightyear 0.31 Wire Protocol & Peer Identity Helpers
* **Epic:** `EP-NET` | **Crate:** `net_protocol` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** multiplayer transport layer, **I want** compact `postcard`-serialized messages routed across a reliable ordered channel for authoritative commands/snapshots and a 15 Hz sequenced unreliable channel for cursor presence, **so that** bandwidth stays flat regardless of factory scale.
* **Acceptance Criteria (Gherkin):**
  * **Given** `ProtocolPlugin` added after `ServerPlugins` / `ClientPlugins` at `10 Hz` (`100 ms` tick duration),  
    **When** the app finalizes,  
    **Then** `ReliableOrderedChannel` (bidirectional ordered reliable) and `CursorUnreliableChannel` (bidirectional sequenced unreliable, `15 Hz`, `retry_unsent_messages = false`) are registered alongside all 9 typed wire messages (`ClientHello`, `ClientCommandRequest`, `ClientCursorUpdate`, `WorldSnapshot`, `PeerRoster`, `AcceptedCommandBatch`, `CommandRejected`, `ChecksumReport`, `PeerCursorBatch`).
  * **Given** any raw player display string and `PlayerId`,  
    **When** `sanitize_peer_name` and `peer_color_for_id` execute,  
    **Then** control characters are stripped, names are clamped to `16` chars (`MAX_PEER_NAME_LEN`) with `P<id>` fallback, and a deterministic RGB color is chosen from `PEER_COLOR_PALETTE`.
* **Traceability:** `crates/net_protocol/src/lib.rs` (`ProtocolPlugin`, `sanitize_peer_name`, `peer_color_for_id`), `crates/net_protocol/src/channels.rs`, `crates/net_protocol/src/messages.rs`, tests `sanitize_peer_name_clamps_and_falls_back`, `protocol_plugin_registers_messages_and_channels`.

#### `HU-NET-020` — Dedicated Headless & In-Process Co-op Authoritative Server
* **Epic:** `EP-NET` | **Crate:** `server_headless`, `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** co-op host, **I want** a shared `AuthoritativeServerPlugin` used identically by `server_headless` and `client_bevy --host` that orders concurrent player commands deterministically and rejects losing race commands selectively, **so that** co-op players share one treasury and world without rule divergence.
* **Acceptance Criteria (Gherkin):**
  * **Given** `AuthoritativeServerPlugin` running either inside `server_headless` or alongside a `Linked` in-process `HostClient` (`client_bevy --host`),  
    **When** multiple clients submit `ClientCommandRequest`s during the same `100 ms` tick window,  
    **Then** `step_authoritative_sim` sorts queued commands by `(player_id, client_seq, arrival_order)`, executes `SimWorld::apply_command`, sends targeted `CommandRejected` only to clients whose commands failed validation/race, and broadcasts `AcceptedCommandBatch` to all welcomed peers.
  * **Given** a peer connects, updates their name via `ClientHello`, or disconnects,  
    **When** `PreUpdate` systems run,  
    **Then** `ConnectedPeerRegistry` allocates monotonic `PlayerId(1..)`, prunes disconnected entities, and broadcasts an updated `PeerRoster` sorted by `PlayerId`.
* **Traceability:** `crates/server_headless/src/lib.rs` (`AuthoritativeServerPlugin`, `AuthoritativeSimWorld`, `ConnectedPeerRegistry`, `step_authoritative_sim`), `crates/server_headless/src/main.rs`, `crates/client_bevy/src/net.rs` (`SessionMode::Host`), integration tests in `crates/server_headless/tests/coop_lockstep.rs`.

#### `HU-NET-030` — Initial & Mid-Session Late-Join `WorldSnapshot` Synchronization
* **Epic:** `EP-NET` | **Crate:** `server_headless`, `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** co-op player joining at session start or mid-game, **I want** the server to send a complete `blake3`-verified `WorldSnapshot` with my assigned `PlayerId` and seamlessly replay subsequent `AcceptedCommandBatch` ticks, **so that** late joiners converge to bit-identical simulation state at any tick.
* **Acceptance Criteria (Gherkin):**
  * **Given** a new `ClientOf` entity connects and completes handshake,  
    **When** `welcome_new_peers` runs,  
    **Then** it serializes `WorldSnapshot::from_world(player_id, sim.world())` and sends it over `ReliableOrderedChannel` before any subsequent tick batches.
  * **Given** a joining client receives `WorldSnapshot`,  
    **When** `WorldSnapshot::restore_world()` verifies `actual_hash == snapshot.state_hash`,  
    **Then** `LocalSimWorld` replaces its state, sets `local_player_id`, drops stale batches `< snap_tick`, and replays all buffered `AcceptedCommandBatch` ticks in lockstep.
* **Traceability:** `crates/server_headless/src/lib.rs` (`welcome_new_peers`), `crates/net_protocol/src/messages.rs` (`WorldSnapshot::from_world`, `restore_world`), `crates/client_bevy/src/net.rs` (`recv_world_snapshots`, `replay_ready_batches`), test `two_udp_clients_and_late_joiner_maintain_lockstep_and_handle_conflicts`.

#### `HU-NET-040` — Throttled 15 Hz Remote Peer `@` Cursors & Floating `[Name]` Tags
* **Epic:** `EP-NET` | **Crate:** `net_protocol`, `server_headless`, `client_bevy` | **Priority:** `Should Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** co-op player, **I want** to see remote teammates' hovered tiles rendered as color-coded `@` glyphs with floating `[Name]` labels on Layer 2, **so that** we can coordinate factory layout in real time without colliding on tiles.
* **Acceptance Criteria (Gherkin):**
  * **Given** a connected client with `has_snapshot == true`,  
    **When** `HoveredTile` changes,  
    **Then** `send_local_cursor_throttled` transmits `ClientCursorUpdate` over `CursorUnreliableChannel` at most every `1/15` s (`CURSOR_SEND_INTERVAL`).
  * **Given** the server receives cursor updates from peers,  
    **When** `broadcast_cursors_throttled` fires at `15 Hz` with `cursors_dirty == true`,  
    **Then** it broadcasts `PeerCursorBatch`, and remote clients render each non-local peer's `@` glyph (`TILE_GLYPH_PEER_CURSOR`) and `Text2d` `[Name]` tag (`PeerCursorLabel`) tinted in `peer.color_rgb`.
* **Traceability:** `crates/client_bevy/src/net.rs` (`send_local_cursor_throttled`, `recv_peer_cursors`), `crates/server_headless/src/lib.rs` (`drain_client_cursors`, `broadcast_cursors_throttled`), `crates/client_bevy/src/map.rs` (`sync_overlay_layer`, `sync_peer_cursor_labels`, `PeerCursorLabel`).

#### `HU-NET-050` — Periodic 50-Tick Checksum Verification & Structured JSONL Desync Telemetry
* **Epic:** `EP-NET` | **Crate:** `net_protocol`, `server_headless`, `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** developer and multiplayer host, **I want** periodic 50-tick `ChecksumReport` broadcasts and optional per-tick JSONL trace files (`--debug-jsonl` / `CHOKEPRICE_DEBUG_JSONL`), **so that** any state divergence is immediately surfaced on the HUD and isolatable to the exact diverging tick and command batch.
* **Acceptance Criteria (Gherkin):**
  * **Given** `next_tick.0 % 50 == 0` (`CHECKSUM_INTERVAL_TICKS`),  
    **When** `step_authoritative_sim` completes a simulation step,  
    **Then** the server broadcasts `ChecksumReport { tick: next_tick, state_hash }` over `ReliableOrderedChannel`, and clients compare `sim.world().state_hash()` against `expected_hash`, setting `SyncStatus::SyncOk` on match or `SyncStatus::Desync` + error toast on mismatch.
  * **Given** `--debug-jsonl <path>` or `CHOKEPRICE_DEBUG_JSONL=<path>` is configured,  
    **When** each 10 Hz tick advances on server or client,  
    **Then** `JsonlDesyncLogger::record` writes one valid JSON line containing `tick`, `role` (`"host"`, `"client"`, or `"headless_server"`), `peer_id`, `command_hash`, and `state_hash`.
* **Traceability:** `crates/net_protocol/src/debug_jsonl.rs` (`JsonlDesyncLogger`, `DesyncLogEntry`, `DesyncLogRole`), `crates/server_headless/src/lib.rs` (`step_authoritative_sim`), `crates/client_bevy/src/net.rs` (`recv_checksum_reports`, `verify_current_tick_checksum`), tests `jsonl_logger_writes_valid_single_line_records`, `host_client_and_remote_udp_client_maintain_lockstep`.

#### `HU-NET-060` — `ClientHello` Mod-Set Hash Handshake & `JoinRejected` Enforcement
* **Epic:** `EP-NET` | **Crate:** `net_protocol`, `server_headless`, `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** multiplayer host, **I want** joining clients to advertise their `mod_set_hash` in `ClientHello` and receive a targeted `JoinRejected { reason }` on `ReliableOrderedChannel` when mismatched, **so that** incompatible mod sets fail cleanly before entering simulation lockstep.
* **Acceptance Criteria (Gherkin):**
  * **Given** `ProtocolPlugin` finalized,  
    **When** client and server register protocol messages,  
    **Then** `ClientHello` carries `mod_set_hash: [u8; 32]` (`ClientToServer`) and `JoinRejected { reason: String }` is registered (`ServerToClient`) on `ReliableOrderedChannel`.
  * **Given** a client sends `ClientHello` whose `mod_set_hash` mismatches `ServerModPolicy::required_mod_set_hash`,  
    **When** `AuthoritativeServerPlugin` processes the handshake,  
    **Then** the server sends `JoinRejected { reason }` over `ReliableOrderedChannel`, refuses `WorldSnapshot`, `PlayerId` allocation, and commands, and disconnects the rejected peer cleanly after packet flush.
* **Traceability:** `crates/net_protocol/src/messages.rs` (`ClientHello`, `JoinRejected`), `crates/server_headless/src/lib.rs` (`ServerModPolicy`, `handle_client_hello`, `evict_rejected_peers`, `drain_client_commands`), `crates/client_bevy/src/net.rs` (`NetSessionState::from_mode_with_mod_hash`, `recv_join_rejected`), tests `protocol_plugin_registers_messages_and_channels`, `client_hello_and_join_rejected_postcard_round_trip`, `coop_lockstep::{matching_non_vanilla_mod_set_hash_connects_and_syncs_with_custom_ruleset, mismatched_mod_set_hash_client_receives_join_rejected_without_snapshot}`.

#### `HU-NET-070` — Unconditional Lightyear Plugin Registration & Dynamic Session Lifecycle
* **Epic:** `EP-NET` | **Crate:** `client_bevy`, `server_headless`, `net_protocol` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player switching seamlessly between Solo, Host Co-op, and Join Co-op sessions from the client UI, **I want** Lightyear client/server plugins and `AuthoritativeServerPlugin` registered unconditionally at startup with dynamic session spawn on connect/enter and full socket/entity/resource teardown on exit, **so that** hosting, joining, and returning to the main menu never leak sockets or entities.
* **Acceptance Criteria (Gherkin):**
  * **Given** `ServerPlugins`, `ClientPlugins`, `ProtocolPlugin`, and `AuthoritativeServerPlugin` registered unconditionally at `App` build time,  
    **When** `AuthoritativeSimWorld` is absent (`MainMenu`, `Solo`, `Join`),  
    **Then** all `AuthoritativeServerPlugin` systems remain completely dormant via `.run_if(resource_exists::<AuthoritativeSimWorld>)`.
  * **Given** a `Join` session entering `AppState::Connecting`,  
    **When** a verified `WorldSnapshot` arrives,  
    **Then** `AppState` transitions via `NextState::set_if_different(AppState::InGame)` preserving the connected `RemoteUdpClient`, whereas `JoinRejected` or cancellation transitions back to `MainMenu` and tears down client entities cleanly.
  * **Given** an active `Host` or `Join` session exiting `AppState::InGame`,  
    **When** `teardown_network_session` runs,  
    **Then** `Disconnect`/`Stop`/`Unlink` trigger, all `Client`/`ClientOf`/`Server` entities despawn, `AuthoritativeSimWorld` is removed, `ConnectedPeerRegistry`/`NetworkingMetadata`/`NetSessionState` reset, and the Host UDP port is immediately rebindable.
* **Traceability:** `crates/client_bevy/src/main.rs` (`configure_client_gameplay_app`), `crates/client_bevy/src/net.rs` (`ClientNetPlugin`, `start_joining_session`, `prepare_ingame_session`, `teardown_network_session`), `crates/server_headless/src/lib.rs` (`teardown_authoritative_server`), `crates/net_protocol/src/debug_jsonl.rs` (`JsonlDesyncLogger::set_role`), tests `main::tests::repeated_state_cycling_leaves_zero_leaked_entities_or_duplicate_resources`, `main::tests::connecting_join_transitions_to_ingame_and_cleans_up_on_exit`, `main::tests::pause_return_to_menu_releases_host_port_with_connected_peer_and_rehosts_same_port`.

#### `HU-NET-080` — Multiplayer Co-op Lobby (`LobbyDraft`, Host Tab & Settings Persistence)
* **Epic:** `EP-NET` | **Crate:** `client_bevy`, `assets/` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player hosting a co-op session from the UI, **I want** a Multiplayer lobby Host tab pre-populated from `UserSettings::multiplayer` where I can configure my callsign, UDP port, and either a New Planet (with seed) or an existing `.cpsave` slot, **so that** hosting a new or saved co-op colony is friction-free and resilient to invalid or occupied ports.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MenuScreen::Multiplayer` entered from the enabled **Multiplayer** button in `assets/ui/menus.ron`,  
    **When** `spawn_multiplayer_menu` initializes `LobbyDraft`,  
    **Then** `player_name`, `host_port`, and `join_addr` pre-populate from `UserSettings::multiplayer`, `SaveCatalog` lists available `.cpsave` slots, and switching between `LobbyTab::Host`/`Join` and `HostWorldMode::NewPlanet`/`SavedSlot` preserves entered fields.
  * **Given** **Start Host** triggered on the Host tab,  
    **When** player callsign, port (`1..=65535`), world source (validated planet+seed or `load_slot`), and `check_udp_port_bindable` succeed,  
    **Then** `player_name` and `default_port` persist to `UserSettings` (`settings.ron`), `ActiveSessionConfig` updates to `SessionMode::Host` (propagating `required_mod_set_hash`), and `AppState` enters `InGame`; invalid inputs, corrupt saves, or occupied UDP ports keep the client in `MenuScreen::Multiplayer` with an exact `LobbyErrorBannerText`.
* **Traceability:** `assets/ui/menus.ron`, `crates/client_bevy/src/ui/mod.rs` (`LobbyTab`, `HostWorldMode`, `LobbyMenuAction`), `crates/client_bevy/src/ui/main_menu.rs` (`LobbyDraft`, `MultiplayerMenuRoot`, `spawn_multiplayer_menu`), `crates/server_headless/src/lib.rs` (`check_udp_port_bindable`), tests `ui::main_menu::tests::{lobby_prefills_from_settings_and_persists_on_host_launch, lobby_host_rejects_invalid_port_occupied_port_and_corrupt_save, lobby_host_launches_saved_cpsave_world_into_authoritative_server}`.

#### `HU-NET-090` — Multiplayer Co-op Lobby (`Join` Tab Address Validation & Persistence)
* **Epic:** `EP-NET` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player joining a co-op host from the UI, **I want** a Join tab where I can enter `<ip:port>` and my callsign with pre-filled `last_join_addr`, **so that** connecting validates addresses cleanly and remembers my last server.
* **Acceptance Criteria (Gherkin):**
  * **Given** `LobbyTab::Join` active on `MenuScreen::Multiplayer`,  
    **When** **Connect** (`LobbyMenuAction::StartJoin`) is clicked,  
    **Then** non-empty callsign and `resolve_join_server_addr` (rejecting malformed or `:0` addresses) are validated, `player_name` and `last_join_addr` persist to `UserSettings` (`settings.ron`), `ActiveSessionConfig` updates to `SessionMode::Join`, and `AppState` transitions to `Connecting`; invalid addresses remain in `MenuScreen::Multiplayer` with an error banner.
* **Traceability:** `crates/client_bevy/src/ui/main_menu.rs` (`handle_start_join`), `crates/client_bevy/src/cli.rs` (`resolve_join_server_addr`, `generate_client_id`), test `ui::main_menu::tests::lobby_join_validates_addr_persists_settings_and_enters_connecting`.

#### `HU-NET-100` — `AppState::Connecting` Handshake Screen, 5-Second Watchdog & Error Banner Return
* **Epic:** `EP-NET` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** joining co-op player, **I want** a dedicated `Connecting` screen showing target address, live handshake stage, a **Cancel** button, and a 5-second timeout guard that returns cleanly to the Multiplayer lobby on any failure, **so that** unreachable hosts or mod mismatches never hang the client or leak sockets.
* **Acceptance Criteria (Gherkin):**
  * **Given** `AppState::Connecting` active,  
    **When** `WorldSnapshot` is received and verified (`NetSessionState::has_snapshot == true`),  
    **Then** `AppState` transitions cleanly to `AppState::InGame` with `ConnectingScreenRoot` despawned.
  * **Given** the player clicks **Cancel** / presses `Esc`, `ConnectingWatchdog` reaches `5.0` seconds, or `Disconnected` / `JoinRejected` / snapshot error occurs,  
    **When** `abort_connecting_to_multiplayer` executes,  
    **Then** `teardown_network_session` destroys all `Client` entities, `AppState` returns atomically to `MainMenu` (`MenuScreen::Multiplayer`, `LobbyTab::Join`), and `LobbyErrorBannerText` + `MenuToastBanner` display the exact reason.
* **Traceability:** `crates/client_bevy/src/ui/connecting.rs` (`ConnectingScreenRoot`, `ConnectingStatusText`), `crates/client_bevy/src/net.rs` (`ConnectingWatchdog`, `ConnectionFailureNotice`, `abort_connecting_to_multiplayer`), tests `ui::connecting::tests::{connecting_screen_renders_status_and_cancel_returns_to_multiplayer_with_banner, connecting_watchdog_times_out_after_5s_tears_down_client_and_shows_reason, connecting_join_rejected_routes_to_multiplayer_with_exact_banner}`.

#### `HU-NET-110` — Saved-World Hosting & CLI `--load <save_path>` Boot (`server_headless` & `client_bevy`)
* **Epic:** `EP-NET` | **Crate:** `server_headless`, `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** host or server operator, **I want** to boot `server_headless --load <save.cpsave>` or `client_bevy [--solo | --host] --load <save.cpsave>` directly from a `.cpsave` file and synchronize joining peers to its exact `state_hash()`, **so that** multi-session co-op campaigns can resume on dedicated or in-process hosts without command divergence.
* **Acceptance Criteria (Gherkin):**
  * **Given** `--load <save_path>` passed to `server_headless` or `client_bevy` (`--solo` or `--host`),  
    **When** `load_authoritative_save_from_path` or `load_save_from_path` decodes and verifies the `.cpsave`,  
    **Then** `AuthoritativeSimWorld` and `ServerModPolicy` initialize from the saved `SimWorld` and `SaveHeader::active_mods` (while `--load` combined with `--planet` or `--join` exits with an error).
  * **Given** a remote UDP peer (and optional in-process `HostClient`) joining a `.cpsave`-initialized server,  
    **When** commands are applied post-load across a `ChecksumReport` boundary,  
    **Then** all peers reach `SYNC OK` with bit-identical `SimWorld::state_hash()`.
* **Traceability:** `crates/server_headless/src/lib.rs` (`load_authoritative_save_from_path`, `ServerSaveLoadError`), `crates/server_headless/src/main.rs` (`parse_cli_from`), `crates/client_bevy/src/save_io.rs` (`load_save_from_path`), `crates/client_bevy/src/cli.rs`, `crates/client_bevy/src/main.rs`, tests `server_headless::tests::parses_load_flag_and_rejects_planet_conflict`, `coop_lockstep::{headless_server_loaded_from_cpsave_syncs_joining_peers_to_identical_state_hash, host_client_loaded_from_cpsave_syncs_remote_udp_peer_to_identical_state_hash}`.

---

### Epic `EP-PER`: Save/Load Persistence, Autosave & User Settings (`client_bevy`)

#### `HU-PER-010` — Cross-Platform User Data Directory Resolution
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player on Linux, Windows, or macOS, **I want** `client_bevy` to resolve platform-standard config, save, and mod directories without extra dependencies or eager filesystem writes, **so that** settings and saves persist cleanly across runs.
* **Acceptance Criteria (Gherkin):**
  * **Given** platform and environment lookup (`CHOKEPRICE_DATA_DIR`, `$XDG_CONFIG_HOME`/`$XDG_DATA_HOME`, `%APPDATA%`, `~/Library/Application Support`, or CWD fallback),  
    **When** `resolve_user_dirs` executes,  
    **Then** it returns `UserDirs { config_dir, saves_dir, mods_dir }`, ignoring relative XDG paths per spec and creating no directories until a write occurs.
* **Traceability:** `crates/client_bevy/src/paths.rs` (`UserDirs`, `Platform`, `resolve_user_dirs`), tests `paths::tests::{linux_prefers_absolute_xdg_vars_then_home_dot_dirs, relative_xdg_values_are_ignored_per_spec, windows_uses_appdata_and_macos_uses_library_application_support, chokeprice_data_dir_override_wins_on_every_platform, missing_home_and_vars_fall_back_to_portable_local_dir}`.

#### `HU-PER-020` — Header-Only `SaveCatalog` Scanning & Newest-First Sorting
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player browsing saves, **I want** `SaveCatalog` to scan `saves_dir` using `sim_core::peek_header` on envelope headers only and sort slots newest-first, **so that** save lists stay fast even for large worlds.
* **Acceptance Criteria (Gherkin):**
  * **Given** `.cpsave`, `.tmp`, foreign, and corrupt files in `saves_dir`,  
    **When** `scan_saves_dir` runs,  
    **Then** it reads only the `12 + header_len` byte prefix via `peek_header`, sorts valid slots descending by `saved_unix_secs`, ignores `.tmp`/foreign files, and records corrupt `.cpsave` files in `SaveCatalog::invalid` without panicking.
* **Traceability:** `crates/client_bevy/src/save_io.rs` (`SaveCatalog`, `SaveSlotEntry`, `read_header_prefix`, `scan_saves_dir`), tests `save_io::tests::{catalog_sorts_newest_first_and_skips_corrupt_tmp_and_foreign_files, header_scan_succeeds_when_payload_is_corrupt}`.

#### `HU-PER-030` — Atomic `.cpsave` Slot Write, Filename Sanitization & Slot Deletion
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player saving or deleting a slot, **I want** slot names sanitized against path traversal and saves written atomically via temp file + flush + rename, **so that** crashes never corrupt existing saves and unsafe paths are rejected.
* **Acceptance Criteria (Gherkin):**
  * **Given** a raw slot name,  
    **When** `SlotName::new` validates it,  
    **Then** empty names, `/`/`\`/`:`/NUL, `.`/`..`, leading dots, and Windows reserved device names return `Err(SaveIoError::InvalidSlotName)` while valid `[A-Za-z0-9 _-]` names (1–48 chars) normalize cleanly.
  * **Given** a valid `SimWorld` and `SlotName`,  
    **When** `save_world_to_slot` or `delete_slot` runs,  
    **Then** writes flush `<slot>.cpsave.tmp` and rename atomically to `<slot>.cpsave` leaving no `.tmp` artifact on success or preserving the prior slot on failure.
* **Traceability:** `crates/client_bevy/src/save_io.rs` (`SlotName`, `write_file_atomic`, `save_world_to_slot`, `delete_slot`), tests `save_io::tests::{slot_name_rejects_traversal_separators_reserved_and_empty, atomic_write_replaces_existing_and_leaves_no_tmp, failed_atomic_write_preserves_previous_slot, delete_slot_removes_file_and_rejects_unsafe_names}`.

#### `HU-PER-040` — Hash-Verified Slot Load & Non-Blocking Mod-Mismatch Warning
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player loading a save, **I want** `load_slot` to verify `blake3` integrity via `sim_core::decode_save` and surface a non-blocking warning when the save's `active_mods` differ from currently enabled mods, **so that** corrupt saves are rejected safely while mod-differing self-contained saves remain loadable with clear risk notice.
* **Acceptance Criteria (Gherkin):**
  * **Given** a valid `.cpsave` matching local `ModStamp`s,  
    **When** `load_slot` executes,  
    **Then** it returns `(SaveHeader, SimWorld, None)` with matching `state_hash`, whereas truncated, missing, or `blake3`-corrupted files return `Err(SaveIoError)` and surface via `HudToast`.
  * **Given** a valid `.cpsave` whose `header.active_mods` hash differs from active local mods,  
    **When** `load_slot` or the UI Save Browser / Continue / Host Saved Colony loader executes,  
    **Then** `SaveCatalog` flags `MOD MISMATCH`, loading remains permitted, and a non-blocking `SaveModMismatchWarning` (`ToastKind::Warning`) informs the player that economy or gameplay behavior may differ.
* **Traceability:** `crates/client_bevy/src/save_io.rs` (`load_slot`, `load_save_from_path`, `SaveModMismatchWarning`, `SaveIoError`, `WorldReloaded`), `crates/client_bevy/src/ui/save_browser.rs`, tests `save_io::tests::{disk_round_trip_preserves_state_hash_and_reports_corrupt_or_missing, mod_mismatch_slot_flags_warning_without_blocking_load}`, `ui::save_browser::tests::save_and_load_records_active_mods_and_warns_non_blocking_on_mismatch`.

#### `HU-PER-050` — Solo-Only Configurable Autosave Timer
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** solo player, **I want** the game to automatically write `autosave.cpsave` at the interval configured in `UserSettings::gameplay.autosave_interval_mins` while playing, **so that** progress is never lost without interrupting co-op sessions or pause menus.
* **Acceptance Criteria (Gherkin):**
  * **Given** `AppState::InGame`, `PlayState::Running`, `SessionMode::Solo`, and `autosave_interval_mins > 0`,  
    **When** `AutosaveTimer` finishes,  
    **Then** `run_autosave` writes `autosave.cpsave` read-only from `LocalSimWorld::world()`, refreshes `SaveCatalog`, and shows an info toast; in `Paused`, `Host`, `Join`, or `interval == 0`, no autosave writes occur.
* **Traceability:** `crates/client_bevy/src/save_io.rs` (`AutosaveTimer`, `run_autosave`), test `save_io::tests::autosave_writes_only_in_solo_running_ingame_and_respects_zero_interval`.

#### `HU-PER-060` — Versioned `UserSettings` (`settings.ron`) Load Fallback, Atomic Persist & Reset
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player customizing preferences, **I want** `UserSettings` (`schema_version = 1`) loaded from `settings.ron` with clamping and safe fallbacks and saved atomically on Apply, **so that** edits survive restarts and malformed files never crash startup.
* **Acceptance Criteria (Gherkin):**
  * **Given** missing, partial, out-of-range, malformed, or future-version `settings.ron`,  
    **When** `UserSettings::load_or_default` runs,  
    **Then** missing/malformed/future files return defaults without overwriting the file on disk, and out-of-range fields clamp deterministically via `sanitized()`.
  * **Given** `UserSettings::persist(&dirs)` invoked on Apply,  
    **When** saving completes,  
    **Then** pretty RON is written atomically via `write_file_atomic` and round-trips losslessly.
* **Traceability:** `crates/client_bevy/src/settings.rs` (`UserSettings`, `DisplaySettings`, `ControlSettings`, `MultiplayerSettings`, `GameplaySettings`, `AudioSettings`), tests `settings::tests::{settings_ron_round_trip_preserves_every_field, partial_or_malformed_ron_falls_back_and_out_of_range_values_clamp, future_schema_version_uses_defaults_without_overwriting_file, persist_is_atomic_and_reset_restores_defaults}`.

#### `HU-PER-070` — Live Settings Reactivity for Window, UI Scale, Camera & Audio
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player adjusting settings, **I want** display mode, resolution, VSync, UI scale, camera pan/zoom tuning, and audio volume to apply immediately without restarting, **so that** changes can be tuned interactively.
* **Acceptance Criteria (Gherkin):**
  * **Given** `UserSettings` changes,  
    **When** reactive systems run,  
    **Then** `PrimaryWindow` updates `WindowMode`, `PresentMode`, and `WindowResolution`, `UiScale` updates, `CameraTuning` drives `camera_controls` pan speed, zoom sensitivity, and zoom inversion, and under `#[cfg(feature = "audio")]` `GlobalVolume` updates cleanly (while non-`audio` builds compile and still persist `AudioSettings`).
* **Traceability:** `crates/client_bevy/src/settings.rs` (`UserSettingsPlugin`, `apply_display_settings`, `apply_camera_tuning`, `apply_audio_settings`), `crates/client_bevy/src/camera.rs` (`CameraTuning`, `next_zoom_target`), tests `settings::tests::{display_settings_map_to_window_mode_present_mode_and_ui_scale, apply_updates_primary_window_and_ui_scale_without_restart, audio_settings_drive_global_volume}`, `camera::tests::camera_tuning_scales_pan_and_inverts_zoom`.

#### `HU-PER-080` — Main Menu Continue & Load Game Slot Browser
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player on the Main Menu, **I want** `Continue` to launch the newest valid save and a `Load Game` screen listing slots with metadata, Load, and confirmed Delete actions, **so that** I can manage and resume campaigns effortlessly.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MenuScreen::Home` or `MenuScreen::LoadGame`,  
    **When** `SaveCatalog` populates the UI,  
    **Then** `Continue` and `Load Game` enable when valid saves exist, `Load Game` displays slot name, planet, tick, credits, building count, UTC timestamp, `MOD MISMATCH` badge if incompatible, two-click `Delete` confirmation, and surfaces any unreadable/corrupt count or load failure on the menu toast banner.
* **Traceability:** `crates/client_bevy/src/ui/save_browser.rs` (`LoadGameMenuRoot`, `spawn_load_game_screen`), `crates/client_bevy/src/ui/main_menu.rs`, `crates/client_bevy/src/ui/mod.rs` (`menu_toast_banner_bundle`), tests `ui::save_browser::tests::{load_screen_lists_slot_metadata_and_loads_selected_slot, delete_requires_confirmation_and_refreshes_catalog}`, `ui::main_menu::tests::{home_continue_disables_without_saves_and_loads_latest_save_when_present, home_continue_corrupt_newest_shows_banner_and_stays_in_menu}`, `brp-visual-smoke`.

#### `HU-PER-090` — Pause Menu Save Game & In-Place Solo Load Panels
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player in a session, **I want** to save my game from the Pause menu (Solo or Host) with overwrite confirmation and load saves in-place (Solo only), **so that** I can checkpoint or reload without leaving the client.
* **Acceptance Criteria (Gherkin):**
  * **Given** `PlayState::Paused` in Solo or Host mode,  
    **When** opening **Save Game**,  
    **Then** a `TextField` prefilled with `<planet>_t<tick>` and clickable existing slots allow saving (reading `AuthoritativeSimWorld::world()` in Host, `LocalSimWorld::world()` in Solo) with two-click overwrite confirmation; in Join mode **Save Game** is disabled (`HOST ONLY`).
  * **Given** `PlayState::Paused` in Solo mode,  
    **When** loading a slot from **Load Game**,  
    **Then** `LocalSimWorld::replace_world` swaps the world cleanly, clears `PendingCommands`, emits `WorldReloaded` (recentering camera and resetting autosave), closes the sub-panel, and resumes `PlayState::Running`; in Host/Join mode **Load Game** is disabled (`SOLO ONLY`).
* **Traceability:** `crates/client_bevy/src/ui/save_browser.rs` (`PauseSavePanelRoot`, `PauseLoadPanelRoot`), `crates/client_bevy/src/ui/pause_menu.rs` (`sync_pause_sub_panel`), `crates/client_bevy/src/sim.rs` (`LocalSimWorld::replace_world`), tests `ui::save_browser::tests::{pause_save_writes_named_slot_and_overwrite_requires_confirm, pause_load_replaces_world_in_place_bumps_epoch_and_resumes, save_disabled_in_join_and_load_disabled_in_coop}`, `brp-visual-smoke`.

#### `HU-PER-100` — Shared Settings Screen (Main Menu & Pause Overlay)
* **Epic:** `EP-PER` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player, **I want** the same Settings panel accessible from both the Main Menu and the Pause Menu with **Apply / Save**, **Reset to Defaults**, and **Back** (discard) actions, **so that** preferences can be tuned before or during play.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MenuScreen::Settings` or `PauseSubPanel::Settings`,  
    **When** editing display, camera, gameplay autosave, audio, or multiplayer defaults in `SettingsDraft`,  
    **Then** **Apply / Save** validates, commits to `UserSettings` (triggering live reactivity), and persists `settings.ron`; **Reset to Defaults** resets the draft and UI widgets; **Back** / `Esc` discards uncommitted changes cleanly.
* **Traceability:** `crates/client_bevy/src/ui/settings_menu.rs` (`SettingsMenuRoot`, `SettingsDraft`, `spawn_pause_settings_panel`), tests `ui::settings_menu::tests::{apply_commits_draft_persists_and_triggers_live_apply, back_discards_draft_and_reset_loads_defaults_into_widgets}`, `brp-visual-smoke`.

---

### Epic `EP-MOD`: Mod Manager, RON Data-Pack Loader & Mod Parity (`client_bevy`, `server_headless`)

#### `HU-MOD-010` — Mod Discovery, Manifest/Dependency Validation & Load-Order Persistence
* **Epic:** `EP-MOD` | **Crate:** `client_bevy` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player or modder, **I want** `ModRegistry` to scan `UserDirs::mods_dir` (and optional dev `./mods/`) for `mod.ron` manifests, isolate malformed/incompatible/missing-dep/cyclic mods without crashing startup, persist enabled mod IDs in load order to `mods_enabled.ron`, and cache `mod_set_hash` + `Vec<ModStamp>`, **so that** broken mods never break the client and valid mods stay deterministic.
* **Acceptance Criteria (Gherkin):**
  * **Given** valid, malformed, duplicate-ID, `min_game_version`-incompatible, missing-dependency, and cyclic-dependency mod folders,  
    **When** `ModRegistry::load_from_dirs` / `scan_mod_roots` executes,  
    **Then** valid mods receive deterministic `blake3` `content_hash` digests, broken mods are marked `ModValidationStatus::Invalid(reason)` without panicking, and `apply_selection` prevents enabling invalid mods or mods whose dependencies are disabled.
  * **Given** valid enabled mod IDs persisted via `EnabledModsConfig::persist`,  
    **When** reloading from `<config_dir>/chokeprice/mods_enabled.ron`,  
    **Then** enabled load order and `mod_set_hash` restore identically, while corrupt/unsupported `mods_enabled.ron` falls back cleanly to vanilla defaults.
* **Traceability:** `crates/client_bevy/src/mods.rs` (`ModRegistry`, `ModPlugin`, `EnabledModsConfig`, `scan_mod_roots`, `compute_mod_dir_content_hash`, `validate_enabled_order`), `crates/client_bevy/src/paths.rs` (`UserDirs::mods_enabled_file`), tests `mods::tests::{discovers_and_isolates_invalid_mod_ron, validates_missing_and_circular_dependencies, persists_and_reloads_enabled_order, mod_set_hash_stability_and_content_sensitivity}`.

#### `HU-MOD-020` — Layered RON Data-Pack Merging (`planets/*.ron`, `economy.ron`, `ui/theme.ron`)
* **Epic:** `EP-MOD` | **Crate:** `client_bevy`, `sim_core` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player enabling multiple data-pack mods, **I want** enabled mods' `planets/*.ron`, `economy.ron`, and `ui/theme.ron` files merged in deterministic load order, **so that** later mods cleanly append or override earlier mods and vanilla defaults.
* **Acceptance Criteria (Gherkin):**
  * **Given** two enabled mods where the second overrides a `PlanetProfile::id`, specific `RulesetOverride` fields, and `UiThemeOverride` fields while leaving other fields unspecified,  
    **When** `merge_enabled_data_packs` / `apply_selection` runs,  
    **Then** `NewGameState` and `LobbyDraft` planet lists reflect appended/overridden planets, `ActiveSessionConfig::ruleset` preserves unoverridden fields from earlier mods while applying later overrides, and `UiTheme` updates immediately when **Apply Mods** is clicked.
* **Traceability:** `crates/client_bevy/src/mods.rs` (`try_merge_enabled_data_packs`), `crates/client_bevy/src/ui/mod.rs` (`UiThemeOverride`, `UiTheme::apply_override`), `crates/sim_core/src/economy.rs` (`RulesetOverride`, `RulesetConfig::apply_override`), `crates/client_bevy/src/state.rs` (`ActiveSessionConfig::build_world`), test `mods::tests::load_order_planet_economy_and_theme_override_precedence`.

#### `HU-MOD-030` — Main Menu Mod Manager UI (`MenuScreen::Mods`)
* **Epic:** `EP-MOD` | **Crate:** `client_bevy`, `assets/` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** player on the Main Menu, **I want** an interactive **Mods** screen displaying discovered mods, validation status, enable/disable toggles, Move Up / Move Down load-order controls, an **Apply Mods** button, and the active `mod_set_hash` prefix, **so that** I can curate my active mod load order without editing config files manually.
* **Acceptance Criteria (Gherkin):**
  * **Given** `MenuScreen::Mods` entered from the enabled **Mods** item in `assets/ui/menus.ron`,  
    **When** `spawn_mods_menu` renders `ModsMenuRoot`,  
    **Then** each mod displays name, version, author, description, validation badge/error, enable toggle (disabled for invalid mods), and Up/Down reorder buttons alongside **Refresh**, **Apply Mods**, **Back**, and active/draft `mod_set_hash` prefix readouts.
  * **Given** valid mods toggled and reordered in `ModsDraft`,  
    **When** **Apply Mods** (`ModsMenuAction::Apply`) executes,  
    **Then** `mods_enabled.ron` persists, `ModRegistry`, `UiTheme`, `SaveCatalog`, and `ActiveSessionConfig` update immediately, and `ModsMenuRoot` reflects the new theme and `mod_set_hash`.
* **Traceability:** `assets/ui/menus.ron`, `crates/client_bevy/src/ui/mod.rs` (`ModsMenuAction`), `crates/client_bevy/src/ui/main_menu.rs` (`ModsMenuRoot`, `ModsDraft`, `spawn_mods_menu`, `dispatch_mods_actions`, `sync_mods_visuals`), tests `ui::main_menu::tests::{mods_screen_lists_valid_and_broken_mods_prevents_enabling_invalid, mods_screen_reorders_toggles_applies_theme_and_updates_hash}`.

#### `HU-MOD-040` — End-to-End Mod-Hash Propagation & Lockstep Parity
* **Epic:** `EP-MOD` | **Crate:** `client_bevy`, `server_headless` | **Priority:** `Must Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** co-op host or joining player with mods enabled, **I want** `ModRegistry::mod_set_hash()` propagated into `ActiveSessionConfig`, `NetSessionState`, `ClientHello`, `ServerModPolicy`, and the Multiplayer Join hash readout, **so that** matching modded peers play in lockstep with shared `RulesetConfig` while mismatched peers receive `JoinRejected` before command submission.
* **Acceptance Criteria (Gherkin):**
  * **Given** a Host/Server and Join client with matching non-vanilla `mod_set_hash` and custom `RulesetConfig`,  
    **When** they connect and execute commands across a 50-tick `ChecksumReport`,  
    **Then** `HostClient` and remote peers pass `ClientHello` validation, use the modded `RulesetConfig`, and converge on identical `SimWorld::state_hash()`.
  * **Given** a client whose `mod_set_hash` differs from `ServerModPolicy::required_mod_set_hash`,  
    **When** `ClientHello` arrives,  
    **Then** the server replies with `JoinRejected { reason }`, ignores any commands from the rejected entity, and the client returns to `MenuScreen::Multiplayer` displaying the exact mismatch message.
* **Traceability:** `crates/client_bevy/src/net.rs` (`NetSessionState::from_mode_with_mod_hash`), `crates/client_bevy/src/main.rs`, `crates/client_bevy/src/ui/main_menu.rs`, `crates/server_headless/src/lib.rs` (`ServerModPolicy`, `handle_client_hello`, `drain_client_commands`), tests `coop_lockstep::{matching_non_vanilla_mod_set_hash_connects_and_syncs_with_custom_ruleset, mismatched_mod_set_hash_client_receives_join_rejected_without_snapshot}`, `ui::connecting::tests::connecting_join_rejected_routes_to_multiplayer_with_exact_banner`.

---

### Epic `EP-DEV`: Developer Observability & Non-Functional Requirements (`NFR-*`)

#### `HU-DEV-010` — Feature-Gated Bevy Remote Protocol (`dev-brp`) Visual Smoke Inspection
* **Epic:** `EP-DEV` | **Crate:** `client_bevy` | **Priority:** `Should Have` | **Status:** `Implemented & Verified`
* **Story:** **As a** developer or AI coding agent, **I want** `RemotePlugin` and `BrpExtrasPlugin` exposed behind `#[cfg(feature = "dev-brp")]`, **so that** automated visual smoke checks can query ECS entities, capture window screenshots, read logs, and cleanly shut down the client.
* **Acceptance Criteria (Gherkin):**
  * **Given** `client_bevy` compiled with `--features dev-brp` (enabled in `[workspace.metadata.dev]`),  
    **When** the client launches,  
    **Then** `RemotePlugin::default()` and `BrpExtrasPlugin` attach to the Bevy `App` to serve BRP queries and `brp_extras/screenshot` / `brp_extras/shutdown` requests.
* **Traceability:** `crates/client_bevy/Cargo.toml`, `crates/client_bevy/src/main.rs` (`#[cfg(feature = "dev-brp")]`), `.agents/skills/brp-visual-smoke/SKILL.md`.

#### `NFR-DET-010` — Bit-for-Bit Cross-Platform Simulation Determinism
* **Category:** Reliability / Determinism (ISO/IEC 25010) | **Scope:** `crates/sim_core`, `crates/net_protocol` | **Status:** `Implemented & Verified`
* **Specification:** Production code in `sim_core` and `net_protocol` shall prohibit `HashMap`, `HashSet`, floating-point types (`f32`/`f64`), OS-seeded RNG (`thread_rng`/`random`), and wall-clock APIs (`Instant`/`SystemTime`). All collections shall use ordered `BTreeMap`/`BTreeSet` or deterministic `Vec` indexing, all fractional values shall use `i64` milli-units (`1_000 == 1.000`) with `i128` intermediates and saturating/checked arithmetic, and all PRNG shall use seeded `ChaCha8Rng`.
* **Verification:** `sim-determinism-gate` ripgrep audit + `cargo test -p sim_core` (including `crates/sim_core/tests/parity.rs`).

#### `NFR-REL-010` — Strict Crate Boundary Isolation & Read-Only Client Mirroring
* **Category:** Maintainability / Modularity (ISO/IEC 25010) | **Scope:** Workspace (`Cargo.toml`, all crates) | **Status:** `Implemented & Verified`
* **Specification:** `sim_core` shall maintain zero dependencies on `bevy`, `bevy_ecs_tilemap`, or `lightyear`; `server_headless` and `net_protocol` shall maintain zero rendering/windowing/audio dependencies; and `client_bevy` presentation/camera/input/HUD systems shall access `LocalSimWorld` exclusively through its immutable `.world(&self) -> &SimWorld` accessor, mutating world state solely via typed `PlayerCommand` dispatch or verified `LocalSimWorld::replace_world(...)` replacement.
* **Verification:** Workspace `Cargo.toml` dependency manifests, private `LocalSimWorld::world` field visibility in `crates/client_bevy/src/sim.rs`, and `cargo check --workspace`.

#### `NFR-SEC-010` — Memory Safety, Panic-Free Production Paths & Release BRP Exclusion
* **Category:** Security & Reliability (ISO/IEC 25010) | **Scope:** Workspace (`Cargo.toml`, `client_bevy`) | **Status:** `Implemented & Verified`
* **Specification:** The workspace shall enforce `unsafe_code = "deny"`, `clippy::correctness = "deny"`, and `clippy::unwrap_used = "deny"` across all crates, and `client_bevy` builds compiled with `--no-default-features` shall completely exclude `bevy_remote` and `bevy_brp_extras` from the binary.
* **Verification:** `Cargo.toml` `[workspace.lints]`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo check -p client_bevy --no-default-features`.

#### `NFR-LEG-010` — Three-Layer Legal, Asset & Trademark Hygiene
* **Category:** Compliance / Governance | **Scope:** Repository-wide | **Status:** `Implemented & Verified`
* **Specification:** Every `.rs`, `.py`, and `.sh` source file shall carry `// SPDX-License-Identifier: MPL-2.0` (`# SPDX-License-Identifier: MPL-2.0` in Python/shell) on line 1; non-code assets under `assets/` shall remain governed by `assets/LICENSE-ASSETS` (All Rights Reserved); and **Apsmark** / **Chokeprice** marks shall remain reserved under `TRADEMARKS.md`.
* **Verification:** Header inspection across `crates/**/*.rs` and `tools/gen_atlas.py`, `LICENSE`, `assets/LICENSE-ASSETS`, and `TRADEMARKS.md`.

---

## 4. Bidirectional Requirements Traceability Matrix (ISO/IEC/IEEE 29148)

| ID | Story / Requirement Title | Primary Code Artifacts | Verification Evidence |
| :--- | :--- | :--- | :--- |
| **`HU-FND-010`** | Declarative RON Planet Profiles | `sim_core/src/profile.rs`, `assets/planets/mars_prototype.ron` | `profile::tests::mars_prototype_ron_parses_cleanly` |
| **`HU-FND-020`** | Isometric ASCII Tile Atlas & Indices | `tools/gen_atlas.py`, `client_bevy/src/atlas.rs` | `atlas.rs` constants & `brp-visual-smoke` |
| **`HU-FND-030`** | Mod Manifests & Mod-Set Hashing | `sim_core/src/mods.rs` (`ModManifest`, `compute_mod_set_hash`) | `mods::tests::compute_mod_set_hash_is_order_independent` |
| **`HU-SIM-010`** | Seeded Procedural Planet Terrain | `sim_core/src/mapgen.rs` (`TerrainGrid::generate`) | `mapgen::tests::same_seed_produces_bit_identical_terrain` |
| **`HU-SIM-020`** | Atomic Place & Demolish Commands | `sim_core/src/command.rs`, `world.rs::apply_command` | `world::tests::rejects_invalid_commands_without_mutating_state_hash` |
| **`HU-SIM-030`** | 4-Connected Network Partitioning | `sim_core/src/network.rs` (`compute_networks`) | `network::tests::disjoint_components_merge_when_bridged_by_conduit` |
| **`HU-SIM-040`** | 10 Hz Production & Treasury Economy | `sim_core/src/world.rs::step`, `economy.rs` | `world::tests::connected_chain_extracts_smelts_exports_and_tracks_rolling_rate` |
| **`HU-SIM-050`** | Per-Building Stall Diagnostics | `sim_core/src/types.rs` (`StallReason`), `world.rs::step` | `world::tests::stall_reasons_for_unlinked_and_starved_buildings` |
| **`HU-SIM-060`** | Canonical Snapshot & Blake3 Hash | `sim_core/src/world.rs` (`canonical_bytes`, `state_hash`) | `world::tests::state_hash_matches_canonical_postcard_bytes_and_changes_on_mutation` |
| **`HU-SIM-070`** | Binary `.cpsave` Envelope & Load | `sim_core/src/save.rs` (`encode_save`, `peek_header`, `decode_save`) | `save::tests::encode_and_decode_round_trip_preserves_world_and_post_load_determinism` |
| **`HU-SIM-080`** | Fixed-Point `RulesetConfig` Overrides | `sim_core/src/economy.rs`, `world.rs::with_ruleset` | `world::tests::sim_world_with_custom_ruleset_overrides_costs_production_and_state_hash` |
| **`HU-VIS-010`** | 3-Layer Isometric Diamond Tilemap | `client_bevy/src/map.rs`, `client_bevy/src/sim.rs` | `map::tests::isometric_diamond_picking_round_trips_every_tile` |
| **`HU-VIS-020`** | Smooth Orthographic Camera Controls | `client_bevy/src/camera.rs` (`CameraControlsPlugin`) | `camera.rs` + `brp-visual-smoke` |
| **`HU-VIS-030`** | Hotkeys `1`–`4` & Conduit Drag-Paint | `client_bevy/src/input.rs` (`orthogonal_path_steps`) | `input::tests::orthogonal_drag_path_is_four_connected_without_gaps` |
| **`HU-VIS-040`** | Economy HUD, Inspector & Toasts | `client_bevy/src/hud.rs`, `sim.rs` (`HudToast`) | `hud::tests::formats_milli_units_cleanly` |
| **`HU-VIS-050`** | Multi-Mode Client CLI Launcher | `client_bevy/src/cli.rs`, `client_bevy/src/main.rs` | `cli::tests::parses_solo_host_and_join_modes` |
| **`HU-VIS-060`** | Hierarchical Client State Machine | `client_bevy/src/state.rs` (`AppState`, `MenuScreen`, `PlayState`) | `main::tests::repeated_state_cycling_leaves_zero_leaked_entities_or_duplicate_resources` |
| **`HU-VIS-070`** | Scoped `InGame` View & Pause Lifecycle | `client_bevy/src/{camera,map,hud,input,sim}.rs` | `main::tests::repeated_state_cycling_leaves_zero_leaked_entities_or_duplicate_resources` |
| **`HU-VIS-080`** | Declarative RON Theme & Menu Layout | `assets/ui/{theme,menus}.ron`, `client_bevy/src/ui/mod.rs` | `ui::tests::{theme_*, menu_layout_*}` |
| **`HU-VIS-090`** | Pure-ECS UI Widgets & Keyboard Focus | `client_bevy/src/ui/widgets.rs` (`MenuButton`, `TextField`, etc.) | `ui::widgets::tests::*` |
| **`HU-VIS-100`** | Main Menu Home & Save-Aware Nav | `client_bevy/src/ui/main_menu.rs` (`MainMenuRoot`, `find_latest_valid_save`) | `ui::main_menu::tests::home_continue_*`, `brp-visual-smoke` |
| **`HU-VIS-110`** | New Game Planet Selector & Seed | `client_bevy/src/ui/main_menu.rs` (`NewGameMenuRoot`, `NewGameState`) | `ui::main_menu::tests::new_game_discovers_planets_*` |
| **`HU-VIS-120`** | About Screen, Controls & Licensing | `client_bevy/src/ui/main_menu.rs` (`AboutMenuRoot`) | `main_menu::spawn_about_menu`, `brp-visual-smoke` |
| **`HU-VIS-130`** | `Esc` Pause Overlay & Clean Exit | `client_bevy/src/ui/pause_menu.rs`, `net.rs::shutdown_active_network_session` | `ui::pause_menu::tests::*`, `brp-visual-smoke` |
| **`HU-NET-010`** | Dual-Channel Lightyear Wire Protocol | `net_protocol/src/lib.rs`, `channels.rs`, `messages.rs` | `net_protocol::tests::protocol_plugin_registers_messages_and_channels` |
| **`HU-NET-020`** | Authoritative Server & Race Tie-Break | `server_headless/src/lib.rs`, `src/main.rs` | `coop_lockstep::two_udp_clients_and_late_joiner_maintain_lockstep_and_handle_conflicts` |
| **`HU-NET-030`** | Initial & Late-Join Snapshot Sync | `server_headless/src/lib.rs`, `client_bevy/src/net.rs` | `coop_lockstep::two_udp_clients_and_late_joiner_maintain_lockstep_and_handle_conflicts` |
| **`HU-NET-040`** | 15 Hz Peer `@` Cursors & `[Name]` Tags | `net_protocol`, `server_headless`, `client_bevy/src/map.rs` | `coop_lockstep::two_udp_clients_and_late_joiner_maintain_lockstep_and_handle_conflicts` |
| **`HU-NET-050`** | 50-Tick Checksums & JSONL Logging | `net_protocol/src/debug_jsonl.rs`, `server_headless`, `net.rs` | `debug_jsonl::tests::jsonl_logger_writes_valid_single_line_records`, `coop_lockstep` |
| **`HU-NET-060`** | `ClientHello` Mod Hash & `JoinRejected` | `net_protocol/src/messages.rs`, `server_headless`, `client_bevy/src/net.rs` | `coop_lockstep::mismatched_mod_set_hash_client_receives_join_rejected_without_snapshot` |
| **`HU-NET-070`** | Dynamic Session Spawn & Teardown | `client_bevy/src/{main,net}.rs`, `server_headless/src/lib.rs` | `main::tests::{connecting_join_transitions_to_ingame_and_cleans_up_on_exit, pause_return_to_menu_releases_host_port_with_connected_peer_and_rehosts_same_port}` |
| **`HU-NET-080`** | Multiplayer Lobby Host Tab & Persist | `assets/ui/menus.ron`, `client_bevy/src/ui/{mod,main_menu}.rs` | `ui::main_menu::tests::{lobby_prefills_*, lobby_host_*}` |
| **`HU-NET-090`** | Multiplayer Lobby Join Tab & Addr Check | `client_bevy/src/{cli.rs,ui/main_menu.rs}` | `ui::main_menu::tests::lobby_join_validates_addr_persists_settings_and_enters_connecting` |
| **`HU-NET-100`** | `Connecting` Screen, 5s Watchdog & Cancel | `client_bevy/src/{net.rs,ui/connecting.rs}` | `ui::connecting::tests::connecting_*` |
| **`HU-NET-110`** | Saved-World Hosting & CLI `--load` | `server_headless/src/{lib,main}.rs`, `client_bevy/src/{cli,main,save_io}.rs` | `coop_lockstep::*_loaded_from_cpsave_*`, `cli::tests::parses_load_*`, `server_headless::tests::parses_load_*` |
| **`HU-PER-010`** | Cross-Platform User Data Dirs | `client_bevy/src/paths.rs` (`UserDirs`, `resolve_user_dirs`) | `paths::tests::*` |
| **`HU-PER-020`** | Header-Only `SaveCatalog` Scan | `client_bevy/src/save_io.rs` (`scan_saves_dir`, `read_header_prefix`) | `save_io::tests::{catalog_sorts_*, header_scan_*}` |
| **`HU-PER-030`** | Atomic Slot Write, Sanitize & Delete | `client_bevy/src/save_io.rs` (`SlotName`, `write_file_atomic`, `delete_slot`) | `save_io::tests::{slot_name_*, atomic_write_*, failed_atomic_*, delete_slot_*}` |
| **`HU-PER-040`** | Verified Slot Load & Mod Warning | `client_bevy/src/save_io.rs` (`load_slot`, `SaveModMismatchWarning`) | `save_io::tests::{disk_round_trip_*, mod_mismatch_*}`, `save_browser::tests::*` |
| **`HU-PER-050`** | Solo-Only Configurable Autosave | `client_bevy/src/save_io.rs` (`AutosaveTimer`, `run_autosave`) | `save_io::tests::autosave_writes_only_in_solo_running_ingame_and_respects_zero_interval` |
| **`HU-PER-060`** | Versioned `UserSettings` (`settings.ron`) | `client_bevy/src/settings.rs` (`UserSettings`, `persist`) | `settings::tests::{settings_ron_*, partial_or_malformed_*, future_schema_*, persist_*}` |
| **`HU-PER-070`** | Live Window, UI Scale, Camera & Audio | `client_bevy/src/{settings,camera}.rs` (`CameraTuning`, `UserSettingsPlugin`) | `settings::tests::{display_*, apply_*, audio_*}, camera::tests::*` |
| **`HU-PER-080`** | Main Menu Continue & Load Browser | `client_bevy/src/ui/{save_browser,main_menu,mod}.rs` | `ui::save_browser::tests::{load_screen_*, delete_*}`, `brp-visual-smoke` |
| **`HU-PER-090`** | Pause Save & In-Place Solo Load | `client_bevy/src/ui/{save_browser,pause_menu}.rs`, `sim.rs::replace_world` | `ui::save_browser::tests::{pause_save_*, pause_load_*, save_disabled_*}`, `brp-visual-smoke` |
| **`HU-PER-100`** | Shared Settings Screen | `client_bevy/src/ui/settings_menu.rs` (`SettingsMenuRoot`, `SettingsDraft`) | `ui::settings_menu::tests::*`, `brp-visual-smoke` |
| **`HU-MOD-010`** | Mod Discovery, Validation & Order | `client_bevy/src/mods.rs` (`ModRegistry`, `EnabledModsConfig`) | `mods::tests::{discovers_*, validates_*, persists_*, mod_set_hash_*}` |
| **`HU-MOD-020`** | Layered RON Data-Pack Merging | `client_bevy/src/mods.rs`, `ui/mod.rs`, `sim_core/src/economy.rs` | `mods::tests::load_order_planet_economy_and_theme_override_precedence` |
| **`HU-MOD-030`** | Main Menu Mod Manager UI | `assets/ui/menus.ron`, `client_bevy/src/ui/main_menu.rs` (`ModsMenuRoot`) | `ui::main_menu::tests::mods_screen_*`, `brp-visual-smoke` |
| **`HU-MOD-040`** | Mod-Hash Propagation & Lockstep | `client_bevy/src/net.rs`, `server_headless/src/lib.rs` | `coop_lockstep::matching_non_vanilla_mod_set_hash_connects_and_syncs_with_custom_ruleset` |
| **`HU-DEV-010`** | Feature-Gated `dev-brp` Smoke Check | `client_bevy/src/main.rs`, `brp-visual-smoke/SKILL.md` | `cargo check -p client_bevy --features dev-brp` |
| **`NFR-DET-010`** | Cross-Platform Determinism | `crates/sim_core`, `crates/net_protocol` | `sim-determinism-gate`, `sim_core/tests/parity.rs` |
| **`NFR-REL-010`** | Crate Isolation & Read-Only Mirror | `Cargo.toml`, `client_bevy/src/sim.rs` | `cargo check --workspace` |
| **`NFR-SEC-010`** | Memory Safety & Panic-Free Code | `Cargo.toml` (`[workspace.lints]`) | `cargo clippy --workspace --all-targets -- -D warnings` |
| **`NFR-LEG-010`** | Three-Layer Legal & Trademark Hygiene | `LICENSE`, `assets/LICENSE-ASSETS`, `TRADEMARKS.md` | SPDX header audit across all `.rs` and `.py` files |