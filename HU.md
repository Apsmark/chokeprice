# Chokeprice — Product Backlog & User Stories (HU)

**Project:** Apsmark / Chokeprice  
**Design Philosophy:** Realism-first, minimalist, solo-maintainable, 100% data-driven, high-QoL isometric ASCII factory & economic strategy simulation.  
**Target Milestone:** `v0.1.0-prototype` (Playable Multiplayer Economic Prototype — December 31, 2026)

---

## Status & Priority Legend

| Status | Meaning |
| :--- | :--- |
| `[DONE]` | Implemented and verified by automated tests in the current repository. |
| `[FIX]` | Existing implementation requires targeted cleanup/hardening before scaling. |
| `[NEXT]` | Required for the **Dec 31, 2026** playable prototype (`v0.1.0`). |
| `[BACKLOG]` | Post-prototype expansion (**2027+**). |

---

## Epic 1: Architecture, Determinism & Data-Driven Foundation

### HU-001: Deterministic Fixed-Point Simulation Core
* **Status:** `[DONE]` | **Priority:** `P0`
* **Story:** As a developer, I want the entire factory and economic simulation to run in a pure-Rust, fixed-point (`i64` milli-units), deterministic crate so that multiplayer peers never desync and headless tests run in milliseconds.
* **Acceptance Criteria:**
  * **Given** two independent `SimWorld` instances initialized from the same `PlanetProfile` seed,
  * **When** 60 interleaved `PlayerCommand` inputs from multiple `PlayerId`s are applied over 1,000 ticks,
  * **Then** both worlds produce bit-identical `blake3` `state_hash()` digests at ticks 250, 500, 750, and 1,000.
  * **And** `crates/sim_core/src` contains zero `HashMap`, `HashSet`, `f32`, `f64`, `thread_rng()`, `bevy_render`, or non-test `.unwrap()`.

### HU-002: Clean Release Build & Overlay Layer Hardening
* **Status:** `[FIX]` | **Priority:** `P0`
* **Story:** As a solo maintainer, I want release builds to exclude debug remote ports and UI overlays to never hide critical alerts so that the prototype is safe to ship and visually reliable.
* **Acceptance Criteria:**
  * **Given** `crates/client_bevy/Cargo.toml`,
  * **When** built with default features (`cargo build -p client_bevy --release`),
  * **Then** `dev-brp` (`RemotePlugin` / `BrpExtrasPlugin`) is **not** compiled or exposed; `dev-brp` only activates via `--features dev-brp` or `just run-brp`.
  * **Given** a stalled building (`!`) or remote peer cursor (`@`) on Layer 2,
  * **When** the local player hovers over that tile,
  * **Then** the local hover highlight renders on a separate overlay sprite/Z-plane so the `!` alert and `@` peer cursor remain visible.
  * **Given** a visible `ErrorToast` UI banner,
  * **When** the player clicks on it,
  * **Then** the click is absorbed by UI (`Hovered`) and does not place or demolish a tile underneath.

### HU-003: Data-Driven Building & Recipe Catalog (Zero Hardcoded Content)
* **Status:** `[NEXT]` | **Priority:** `P0`
* **Story:** As a solo developer, I want building costs, throughput caps, power draw, and smelting recipes loaded from `.ron` data files so that I can balance the economy or add new industries without recompiling Rust logic.
* **Acceptance Criteria:**
  * **Given** an `assets/data/buildings.ron` and `assets/data/recipes.ron` schema loaded into `sim_core`,
  * **When** the simulation starts,
  * **Then** all building costs, demolition refund ratios, extraction rates, and `ExportHub` throughput caps are read from data rather than hardcoded constants in `economy.rs`.
  * **And** invalid or negative RON values are rejected at load time with a clear `Result` error.

---

## Epic 2: Isometric ASCII Presentation & Realistic Planetary Environments

### HU-004: 3-Layer Isometric Diamond ASCII Viewport
* **Status:** `[DONE]` | **Priority:** `P0`
* **Story:** As a player, I want a crisp, high-contrast isometric ASCII tilemap with smooth pan/zoom and exact mouse picking so that I can read complex factories instantly without heavy 3D graphics.
* **Acceptance Criteria:**
  * **Given** a 64×64 planet grid rendered via `bevy_ecs_tilemap` (`IsoCoordSystem::Diamond`),
  * **When** the player pans (WASD/Arrows/Middle-drag), zooms (Scroll), and hovers any tile,
  * **Then** `TilePos::from_world_pos` round-trips 100% of tiles accurately and updates the bottom-left inspector bar.
  * **And** the tile atlas (`tools/gen_atlas.py`) generates deterministically with zero external image dependencies.

### HU-005: Realistic Planetary Profile System (Mars Prototype)
* **Status:** `[DONE]` | **Priority:** `P0`
* **Story:** As a player, I want to land on a procedurally generated Martian surface defined by realistic physical parameters (solar irradiance, ore vein clustering, unbuildable basalt ridges) so that geography dictates my factory layout.
* **Acceptance Criteria:**
  * **Given** `assets/planets/mars_prototype.ron`,
  * **When** `TerrainGrid::generate` runs with `ChaCha8Rng`,
  * **Then** it deterministically generates clustered `IronSeam`, `SiliconVein`, and `BasaltRidge` obstacles while keeping the central landing zone buildable.
  * **And** `solar_efficiency_milli == 0` realistically halts solar-dependent extraction and processing.

### HU-006: Distinct Resource Chains & Realistic Throughput Bottlenecks
* **Status:** `[NEXT]` | **Priority:** `P0`
* **Story:** As a player, I want Iron and Silicon to refine into distinct industrial commodities (Structural Steel vs. Microchips) and `ExportHub`s to have realistic throughput caps so that scaling logistics and choosing which vein to mine actually matters.
* **Acceptance Criteria:**
  * **Given** an `Extractor` on an `IronSeam` vs. a `SiliconVein`,
  * **When** ore is routed to a `Processor`,
  * **Then** `IronOre` smelts into `Steel` and `SiliconOre` refines into `Microchips` (tracked separately in network flow and market inventory).
  * **Given** a network producing more goods than a single `ExportHub`'s `max_export_per_tick_milli`,
  * **When** `SimWorld::step()` runs,
  * **Then** excess output is bottlenecked and the HUD/inspector clearly indicates export saturation, incentivizing building additional hubs.

### HU-007: Multi-Planet Physical Rulesets (Earth, Moon, Gas Giant)
* **Status:** `[BACKLOG]` | **Priority:** `P2`
* **Story:** As a player, I want to start campaigns on radically different real-world planets (Earth-like biosphere, Airless Moon, Gas Giant upper atmosphere) where gravity, atmosphere, and terrain physics change how buildings operate.
* **Acceptance Criteria:**
  * **Given** a `PlanetProfile` declaring `atmosphere_pressure_milli`, `gravity_milli`, and `surface_type` (`Rocky`, `Oceanic`, `GasGiant`),
  * **When** a session loads a Gas Giant profile,
  * **Then** buildings require floating aerostat platforms and wind-turbine power instead of solar/regolith foundations, driven entirely by data rules.

---

## Epic 3: Dynamic Commodity Market & Rival Economic Agents (The "Chokeprice" Hook)

### HU-008: Dynamic Supply-and-Demand Commodity Market
* **Status:** `[NEXT]` | **Priority:** `P0`
* **Story:** As a player, I want commodity prices to rise during shortages and crash when flooded so that over-producing one resource punishes my margins and forces strategic pivots.
* **Acceptance Criteria:**
  * **Given** a deterministic `CommodityMarket` in `sim_core` tracking `Steel` and `Microchips` spot prices in `i64` milli-credits,
  * **When** the player or a rival exports volume onto the market during a tick,
  * **Then** that commodity's spot price drops proportionally (clamped between a realistic floor and ceiling) and mean-reverts slowly when supply dries up.
  * **And** the top-bar HUD displays live spot prices and directional trend arrows (`▲` / `▼`) for each commodity.

### HU-009: Abstracted Rival Corporation Agents
* **Status:** `[NEXT]` | **Priority:** `P0`
* **Story:** As a player, I want competing AI corporations to land on the same planet, claim contested ore deposits, and flood the market so that I have a real economic reason to scale fast and outmaneuver competitors.
* **Acceptance Criteria:**
  * **Given** 1–2 deterministic `RivalCorp` agents initialized from the planet seed in `sim_core`,
  * **When** the simulation advances,
  * **Then** each rival periodically claims unclaimed ore tiles (rendered with `*` `TILE_GLYPH_RIVAL_CLAIM` and `TILE_CLAIMED_BORDER`, blocking player placement on those tiles).
  * **And** rivals inject abstracted production volume into the shared `CommodityMarket`, visibly depressing prices and triggering a concise HUD alert banner (e.g., `"Valkyrie Corp flooded Steel (-18%)"`).
  * **And** the top-bar HUD displays a compact Market Share comparison (Player Co. vs. Rival Corps).

### HU-010: Economic Warfare & Claim Buyouts
* **Status:** `[BACKLOG]` | **Priority:** `P2`
* **Story:** As a player, I want to buy out a rival's resource claim or intentionally dump a commodity to bankrupt a competitor so that economic rivalry has active counterplay.
* **Acceptance Criteria:**
  * **Given** a rival-claimed tile and sufficient company treasury,
  * **When** a player issues `PlayerCommand::BuyoutClaim { pos }`,
  * **Then** the claim transfers to the player's company if the buyout price is met, updating both `sim_core` and all co-op clients deterministically.

---

## Epic 4: HOI4-Style Shared-Company Co-op Multiplayer

### HU-011: Host-Authoritative Shared-Company Co-op Lockstep
* **Status:** `[DONE]` | **Priority:** `P0`
* **Story:** As a player, I want to host or join a co-op session where 2–4 friends control the *same* company and treasury simultaneously so we can divide and conquer a complex factory.
* **Acceptance Criteria:**
  * **Given** `client_bevy --host` (or `server_headless`) and 2+ `client_bevy --join` clients,
  * **When** players submit concurrent or conflicting commands on the same tick,
  * **Then** the host resolves them deterministically by `(player_id, client_seq, arrival_order)`, deducts treasury once, sends targeted `CommandRejected` to the loser, and maintains `SYNC OK` across 50-tick `ChecksumReport`s.
  * **And** late joiners receive a verified `WorldSnapshot` and see live colored `@` peer cursors with `[Name]` tags.

### HU-012: Co-op Division Roles & In-Game Lobby
* **Status:** `[BACKLOG]` | **Priority:** `P2`
* **Story:** As a co-op team, we want to connect via a simple in-game menu and optionally assign company roles (e.g., Extraction Lead, Logistics Lead, Market Director) so we don't accidentally overwrite each other's budgets.
* **Acceptance Criteria:**
  * **Given** a startup UI screen (`Solo`, `Host LAN`, `Join IP`),
  * **When** players connect,
  * **Then** they can enter a session without CLI flags and toggle optional budget caps per player.

---

## Epic 5: Low-Friction, High-Dopamine QoL

### HU-013: Instant Feedback & Drag-Paint Construction
* **Status:** `[DONE]` | **Priority:** `P0`
* **Story:** As a player with low tolerance for tedious clicking, I want hotkeys `1`–`4`, gapless conduit drag-painting, invalid-tile red previews, and immediate `!` stall alerts so building feels effortless.
* **Acceptance Criteria:**
  * **Given** `Conduit` (`2`) is selected,
  * **When** the player holds Left-Click and drags rapidly across the isometric grid,
  * **Then** `orthogonal_path_steps` fills every intermediate 4-connected tile without gaps and suppresses repetitive `TileOccupied` toast spam.

### HU-014: A* Auto-Routing Conduits Around Obstacles
* **Status:** `[NEXT]` | **Priority:** `P1`
* **Story:** As a player, I want to drag from an Extractor to a Processor and have the game automatically route conduits around Basalt Ridges so I spend time on strategy instead of manual pathing.
* **Acceptance Criteria:**
  * **Given** `Conduit` (`2`) is selected and the player Shift-drags (or drags) from tile A to tile B,
  * **When** unbuildable `BasaltRidge` or rival tiles block the straight line,
  * **Then** a client-side A* preview highlights the shortest valid buildable path and commits the batch of `PlaceBuilding` commands on mouse release.

### HU-015: Blueprint Copy-Paste (`Ctrl+C` / `Ctrl+V`)
* **Status:** `[NEXT]` | **Priority:** `P1`
* **Story:** As a player, I want to box-select a working factory module and stamp copies of it across the map so scaling up takes seconds.
* **Acceptance Criteria:**
  * **Given** a player selects a rectangular tile region with `Ctrl+C`,
  * **When** they move the cursor and click with `Ctrl+V`,
  * **Then** a ghost preview shows valid/invalid tiles in the footprint and submits all valid `PlaceBuilding` commands atomically via `PendingCommands`.

### HU-016: 10-Second Interactive Legend & Control Hint (`H`)
* **Status:** `[NEXT]` | **Priority:** `P1`
* **Story:** As a first-time player, I want a minimal toggleable legend explaining `# = ^ $ ! @ *` and controls without reading a manual so I can start playing in under 10 seconds.
* **Acceptance Criteria:**
  * **Given** a new game session,
  * **When** the player presses `H` (or views the compact corner legend),
  * **Then** a clean, non-intrusive overlay shows glyph meanings, hotkeys (`1-4`, `LMB`, `RMB`, `WASD`, `Scroll`), and disappears with one keypress.

---

## Epic 6: Solo Playability & AI Assistants

### HU-017: Deterministic Rust Utility AI Division Managers
* **Status:** `[BACKLOG]` | **Priority:** `P2`
* **Story:** As a solo player, I want to toggle automated division managers (e.g., "Auto-expand Iron Mining", "Auto-balance Export Hubs") so I can enjoy multi-player-scale complexity alone.
* **Acceptance Criteria:**
  * **Given** a solo player enables a deterministic `UtilityAiManager` in `sim_core`,
  * **When** a bottleneck or idle resource vein is detected,
  * **Then** the manager emits standard `PlayerCommand` actions within its allocated budget while remaining 100% deterministic.

### HU-018: Optional Local-LLM Strategic Command Parser
* **Status:** `[BACKLOG]` | **Priority:** `P3`
* **Story:** As a solo player, I want to optionally type natural-language executive orders ("undercut Valkyrie on Steel and stockpile Microchips") that translate into structured parameters for the Rust Utility AI.
* **Acceptance Criteria:**
  * **Given** an optional external/local LLM bridge behind a feature flag,
  * **When** a player enters a strategic directive,
  * **Then** the LLM outputs strictly validated JSON policy weights consumed by `UtilityAiManager`—never raw tile coordinates or direct `SimWorld` mutations.